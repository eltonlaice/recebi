package io.github.eltonlaice.recebi

import android.content.Context

/** Device settings. Pairing is typed in by hand for now (QR code from the portal later). */
class Config(ctx: Context) {
    private val p = ctx.applicationContext.getSharedPreferences("recebi", Context.MODE_PRIVATE)

    var serverUrl: String
        get() = p.getString("server_url", "")!!
        set(v) = p.edit().putString("server_url", v.trim().trimEnd('/')).apply()
    var deviceId: String
        get() = p.getString("device_id", "")!!
        set(v) = p.edit().putString("device_id", v.trim()).apply()
    var secret: String
        get() = p.getString("secret", "")!!
        set(v) = p.edit().putString("secret", v.trim()).apply()

    /** Wallet number per SIM subscription id, confirmed by the merchant (Android cannot always read it). */
    var simNumbers: Map<Int, String>
        get() = p.all.filterKeys { it.startsWith("sim_") }
            .mapNotNull { (k, v) -> k.removePrefix("sim_").toIntOrNull()?.let { it to v as String } }.toMap()
        set(v) = p.edit().apply {
            p.all.keys.filter { it.startsWith("sim_") }.forEach(::remove)
            v.filterValues(String::isNotBlank).forEach { (id, n) -> putString("sim_$id", n.trim()) }
        }.apply()

    var lastInboxScan: Long
        get() = p.getLong("last_inbox_scan", 0)
        set(v) = p.edit().putLong("last_inbox_scan", v).apply()
    var lastSync: Long
        get() = p.getLong("last_sync", 0)
        set(v) = p.edit().putLong("last_sync", v).apply()
    var lastError: String?
        get() = p.getString("last_error", null)
        set(v) = p.edit().putString("last_error", v).apply()

    val paired get() = serverUrl.isNotEmpty() && deviceId.isNotEmpty() && secret.isNotEmpty()

    /** Number for the SIM that received the SMS; with a single configured SIM, that one. */
    fun accountFor(subId: Int): String? = simNumbers[subId] ?: simNumbers.values.singleOrNull()
}
