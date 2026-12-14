package io.github.eltonlaice.recebi

import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper

/** Local copy of every wallet SMS. The phone is the source of truth; the server gets a copy. */
data class Sms(
    val id: Long, // also the per-device `seq` sent to the server
    val provider: String,
    val subId: Int,
    val slot: Int?,
    val account: String?,
    val smsTime: Long,
    val body: String,
    val txId: String?,
    val kind: String?,
    val amount: Long?,
    val payerNumber: String?,
    val payerName: String?,
    val balance: Long?,
    val usedAt: Long?,
    val note: String?,
    val sync: Int,
)

object SyncState {
    const val PENDING = 0
    const val SENT = 1
    const val REJECTED = 2
    const val UNRECOGNIZED = 3 // parser did not understand it; never sent
}

class Db private constructor(ctx: Context) : SQLiteOpenHelper(ctx, "recebi.db", null, 1) {

    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL(
            """CREATE TABLE sms (
                id INTEGER PRIMARY KEY AUTOINCREMENT, -- AUTOINCREMENT: seq is never reused
                sender TEXT NOT NULL,
                provider TEXT NOT NULL,
                sub_id INTEGER NOT NULL,
                slot INTEGER,
                account TEXT,
                sms_time INTEGER NOT NULL,
                body TEXT NOT NULL,
                tx_id TEXT, kind TEXT, amount INTEGER, payer_number TEXT, payer_name TEXT, balance INTEGER,
                used_at INTEGER, note TEXT,
                sync INTEGER NOT NULL,
                UNIQUE (sender, body) -- the receiver and the inbox scan may both see the same SMS
            )"""
        )
    }

    override fun onUpgrade(db: SQLiteDatabase, old: Int, new: Int) {}

    /** Returns true if the SMS was new. */
    fun insert(sender: String, provider: Provider, subId: Int, slot: Int?, account: String?, smsTime: Long, body: String, p: Parsed?): Boolean {
        val v = ContentValues().apply {
            put("sender", sender); put("provider", provider.id); put("sub_id", subId); put("slot", slot)
            put("account", account); put("sms_time", smsTime); put("body", body)
            put("sync", if (p == null) SyncState.UNRECOGNIZED else SyncState.PENDING)
            if (p != null) {
                put("tx_id", p.txId); put("kind", p.kind); put("amount", p.amount)
                put("payer_number", p.payerNumber); put("payer_name", p.payerName); put("balance", p.balance)
            }
        }
        return writableDatabase.insertWithOnConflict("sms", null, v, SQLiteDatabase.CONFLICT_IGNORE) != -1L
    }

    /** Oldest first, so the server sees `seq` in order. Rows without an account wait for the SIM to be configured. */
    fun pending(limit: Int): List<Sms> =
        query("SELECT * FROM sms WHERE sync = ${SyncState.PENDING} AND account IS NOT NULL ORDER BY id LIMIT $limit")

    fun setSync(ids: List<Long>, state: Int) {
        if (ids.isEmpty()) return
        writableDatabase.execSQL("UPDATE sms SET sync = $state WHERE id IN (${ids.joinToString()})")
    }

    /** Counter search: payer number, name, amount ("500" or "500,03") or part of the transaction id. */
    fun search(q: String, limit: Int = 200): List<Sms> {
        val t = q.trim()
        if (t.isEmpty()) return query("SELECT * FROM sms ORDER BY sms_time DESC LIMIT $limit")
        val like = "%$t%"
        val cents = if (t.any(Char::isDigit)) SmsParser.cents(t) ?: -1 else -1
        return query(
            """SELECT * FROM sms WHERE payer_number LIKE ? OR payer_name LIKE ? OR tx_id LIKE ? OR amount = ?
               ORDER BY sms_time DESC LIMIT $limit""",
            arrayOf(like, like, like, cents.toString()),
        )
    }

    /** Marks a payment as used at the counter; it goes to the server on the next sync. */
    fun markUsed(id: Long, note: String?) {
        writableDatabase.execSQL(
            "UPDATE sms SET used_at = ?, note = ?, sync = CASE WHEN sync = ${SyncState.SENT} THEN ${SyncState.PENDING} ELSE sync END WHERE id = ?",
            arrayOf(System.currentTimeMillis(), note?.ifBlank { null }, id),
        )
    }

    /** Fills in the wallet number for SMS that arrived before the SIM was configured. */
    fun fillAccounts(numbers: Map<Int, String>) {
        for ((subId, number) in numbers) {
            writableDatabase.execSQL("UPDATE sms SET account = ? WHERE account IS NULL AND sub_id = ?", arrayOf(number, subId))
        }
        numbers.values.singleOrNull()?.let { only -> // single SIM: unknown sub ids belong to it
            writableDatabase.execSQL("UPDATE sms SET account = ? WHERE account IS NULL", arrayOf(only))
        }
    }

    fun count(state: Int): Int =
        readableDatabase.rawQuery("SELECT count(*) FROM sms WHERE sync = $state", null).use { it.moveToFirst(); it.getInt(0) }

    private fun query(sql: String, args: Array<String>? = null): List<Sms> =
        readableDatabase.rawQuery(sql, args).use { c -> buildList { while (c.moveToNext()) add(c.toSms()) } }

    private fun Cursor.toSms() = Sms(
        id = long("id")!!, provider = str("provider")!!, subId = long("sub_id")!!.toInt(), slot = long("slot")?.toInt(),
        account = str("account"), smsTime = long("sms_time")!!, body = str("body")!!, txId = str("tx_id"), kind = str("kind"),
        amount = long("amount"), payerNumber = str("payer_number"), payerName = str("payer_name"), balance = long("balance"),
        usedAt = long("used_at"), note = str("note"), sync = long("sync")!!.toInt(),
    )

    private fun Cursor.str(col: String) = getColumnIndexOrThrow(col).let { if (isNull(it)) null else getString(it) }
    private fun Cursor.long(col: String) = getColumnIndexOrThrow(col).let { if (isNull(it)) null else getLong(it) }

    companion object {
        @Volatile private var instance: Db? = null
        fun get(ctx: Context): Db = instance ?: synchronized(this) { instance ?: Db(ctx.applicationContext).also { instance = it } }
    }
}
