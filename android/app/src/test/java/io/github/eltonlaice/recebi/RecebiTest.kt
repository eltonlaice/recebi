package io.github.eltonlaice.recebi

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class RecebiTest {
    @Test
    fun cents() {
        assertEquals(150000L, SmsParser.cents("1,500.00"))
        assertEquals(150000L, SmsParser.cents("1.500,00"))
        assertEquals(150000L, SmsParser.cents("1 500,00"))
        assertEquals(50003L, SmsParser.cents("500.03"))
        assertEquals(50000L, SmsParser.cents("500"))
        assertEquals(150000000L, SmsParser.cents("1.500.000")) // thousands only, no decimals
        assertNull(SmsParser.cents("MT"))
    }

    @Test
    fun provider() {
        assertEquals(Provider.MPESA, SmsParser.provider("M-PESA"))
        assertEquals(Provider.EMOLA, SmsParser.provider("e-Mola"))
        assertNull(SmsParser.provider("+258841234567"))
    }

    @Test
    fun signatureMatchesOpenssl() {
        // printf '{}' | openssl dgst -sha256 -hmac secret
        assertEquals("77325902caca812dc259733aacd046b73817372c777b8d95b402647474516e13", Sync.sign("secret", "{}".toByteArray()))
    }

    @Test
    fun syncBodyHasServerFields() {
        val s = Sms(7, "mpesa", 1, 0, "840000001", 0, "texto", "TX1", "received", 50003, "841112222", null, null, null, null, 0)
        val item = JSONObject(Sync.body(listOf(s))).getJSONArray("items").getJSONObject(0)
        assertEquals(7L, item.getLong("seq"))
        assertEquals("1970-01-01T00:00:00Z", item.getString("sms_time"))
        assertEquals(JSONObject.NULL, item.get("used_at"))
        listOf("slot", "provider", "account", "tx_id", "kind", "amount", "payer_number", "payer_name", "balance", "body", "note")
            .forEach { assert(item.has(it)) { "missing $it" } }
    }

    @Test
    fun parseResponse() {
        val (acked, rejected) = Sync.parseResponse("""{"acked":[1,2],"rejected":[{"seq":3,"error":"x"}]}""")
        assertEquals(listOf(1L, 2L), acked)
        assertEquals(listOf(3L), rejected)
    }
}
