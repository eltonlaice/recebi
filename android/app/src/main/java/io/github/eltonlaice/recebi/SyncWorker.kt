package io.github.eltonlaice.recebi

import android.content.Context
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.time.Instant
import java.util.concurrent.TimeUnit
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/** Sends pending SMS to the server in batches whenever there is internet. WorkManager retries with backoff. */
class SyncWorker(ctx: Context, params: WorkerParameters) : CoroutineWorker(ctx, params) {

    override suspend fun doWork(): Result = withContext(Dispatchers.IO) {
        val cfg = Config(applicationContext)
        if (!cfg.paired) return@withContext Result.success()
        val db = Db.get(applicationContext)
        try {
            while (true) {
                val batch = db.pending(50)
                if (batch.isEmpty()) break
                val (acked, rejected) = Sync.post(cfg, Sync.body(batch))
                db.setSync(acked, SyncState.SENT)
                db.setSync(rejected, SyncState.REJECTED)
                cfg.lastSync = System.currentTimeMillis()
                cfg.lastError = null
                if (acked.isEmpty() && rejected.isEmpty()) break // server answered but took nothing: don't spin
            }
            Result.success()
        } catch (e: IOException) {
            cfg.lastError = e.message
            Result.retry()
        }
    }

    companion object {
        private val online = Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()

        /** Runs as soon as there is a network. APPEND keeps SMS that arrive mid-sync from waiting for the next one. */
        fun enqueue(ctx: Context) {
            val req = OneTimeWorkRequestBuilder<SyncWorker>()
                .setConstraints(online)
                .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS)
                .build()
            WorkManager.getInstance(ctx).enqueueUniqueWork("sync", ExistingWorkPolicy.APPEND_OR_REPLACE, req)
        }

        /** Safety net: also tries every 15 minutes (Android's minimum). */
        fun schedulePeriodic(ctx: Context) {
            val req = PeriodicWorkRequestBuilder<SyncWorker>(15, TimeUnit.MINUTES).setConstraints(online).build()
            WorkManager.getInstance(ctx).enqueueUniquePeriodicWork("sync-periodic", ExistingPeriodicWorkPolicy.KEEP, req)
        }
    }
}

/** The /sync protocol, kept free of Android types so it can be unit tested on the JVM. */
object Sync {
    fun body(batch: List<Sms>): String = JSONObject().put("items", JSONArray(batch.map { s ->
        JSONObject()
            .put("seq", s.id).put("slot", s.slot ?: JSONObject.NULL)
            .put("provider", s.provider).put("account", s.account)
            .put("tx_id", s.txId).put("kind", s.kind).put("amount", s.amount)
            .put("payer_number", s.payerNumber ?: JSONObject.NULL).put("payer_name", s.payerName ?: JSONObject.NULL)
            .put("balance", s.balance ?: JSONObject.NULL)
            .put("sms_time", Instant.ofEpochMilli(s.smsTime).toString()).put("body", s.body)
            .put("used_at", s.usedAt?.let { Instant.ofEpochMilli(it).toString() } ?: JSONObject.NULL)
            .put("note", s.note ?: JSONObject.NULL)
    })).toString()

    /** hex(HMAC-SHA256(secret, body)): must match the server's `signature_ok`. */
    fun sign(secret: String, body: ByteArray): String =
        Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(secret.toByteArray(), "HmacSHA256")) }
            .doFinal(body).joinToString("") { "%02x".format(it) }

    /** Returns (acked, rejected) seqs. Any network or HTTP error is an IOException, so the worker retries. */
    fun post(cfg: Config, body: String): Pair<List<Long>, List<Long>> {
        val bytes = body.toByteArray()
        val conn = URL("${cfg.serverUrl}/sync").openConnection() as HttpURLConnection
        try {
            conn.requestMethod = "POST"
            conn.connectTimeout = 15_000
            conn.readTimeout = 30_000
            conn.doOutput = true
            conn.setRequestProperty("Content-Type", "application/json")
            conn.setRequestProperty("X-Device-Id", cfg.deviceId)
            conn.setRequestProperty("X-Signature", sign(cfg.secret, bytes))
            conn.outputStream.use { it.write(bytes) }
            val code = conn.responseCode
            if (code !in 200..299) {
                val err = conn.errorStream?.bufferedReader()?.readText().orEmpty()
                throw IOException("HTTP $code $err".trim())
            }
            return parseResponse(conn.inputStream.bufferedReader().readText())
        } finally {
            conn.disconnect()
        }
    }

    fun parseResponse(json: String): Pair<List<Long>, List<Long>> {
        val o = JSONObject(json)
        val acked = o.getJSONArray("acked").let { a -> List(a.length()) { a.getLong(it) } }
        val rejected = o.getJSONArray("rejected").let { a -> List(a.length()) { a.getJSONObject(it).getLong("seq") } }
        return acked to rejected
    }
}
