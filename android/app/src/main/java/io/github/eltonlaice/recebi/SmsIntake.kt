package io.github.eltonlaice.recebi

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.provider.Telephony
import android.telephony.SubscriptionManager

/** Single entry point for every SMS, whether it comes from the live receiver or the inbox scan. */
object SmsIntake {
    fun record(ctx: Context, sender: String, body: String, smsTime: Long, subId: Int) {
        val provider = SmsParser.provider(sender) ?: return // not a wallet SMS
        val inserted = Db.get(ctx).insert(
            sender, provider, subId, slotOf(ctx, subId), Config(ctx).accountFor(subId), smsTime, body,
            SmsParser.parse(provider, body),
        )
        if (inserted) SyncWorker.enqueue(ctx)
    }

    /**
     * Catches SMS that arrived while the app was not running (killed by battery savers, phone rebooted...).
     * Reads the inbox from the last scan onwards; duplicates are ignored by the database.
     */
    fun scanInbox(ctx: Context) {
        val cfg = Config(ctx)
        var newest = cfg.lastInboxScan
        ctx.contentResolver.query(
            Telephony.Sms.Inbox.CONTENT_URI,
            arrayOf(Telephony.Sms.ADDRESS, Telephony.Sms.BODY, Telephony.Sms.DATE, Telephony.Sms.SUBSCRIPTION_ID),
            "${Telephony.Sms.DATE} > ?", arrayOf(cfg.lastInboxScan.toString()), "${Telephony.Sms.DATE} ASC",
        )?.use { c ->
            while (c.moveToNext()) {
                val date = c.getLong(2)
                record(ctx, c.getString(0) ?: continue, c.getString(1) ?: continue, date, c.getInt(3))
                newest = maxOf(newest, date)
            }
        }
        cfg.lastInboxScan = newest
    }

    private fun slotOf(ctx: Context, subId: Int): Int? = try {
        ctx.getSystemService(SubscriptionManager::class.java).getActiveSubscriptionInfo(subId)?.simSlotIndex
    } catch (_: SecurityException) {
        null
    }
}

class SmsReceiver : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        val parts = Telephony.Sms.Intents.getMessagesFromIntent(intent) ?: return
        val subId = intent.getIntExtra(SubscriptionManager.EXTRA_SUBSCRIPTION_INDEX, intent.getIntExtra("subscription", -1))
        // A long SMS arrives in several parts; join them per sender.
        parts.groupBy { it.originatingAddress }.forEach { (sender, msgs) ->
            // ponytail: phone receive time, like the inbox DATE column; the operator's own timestamp is
            // inside the SMS text and can replace it once the parsers exist.
            SmsIntake.record(ctx, sender ?: return@forEach, msgs.joinToString("") { it.messageBody }, System.currentTimeMillis(), subId)
        }
    }
}
