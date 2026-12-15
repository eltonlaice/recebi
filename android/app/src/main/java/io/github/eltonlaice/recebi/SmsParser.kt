package io.github.eltonlaice.recebi

enum class Provider(val id: String, val label: String) {
    MPESA("mpesa", "M-Pesa"), EMOLA("emola", "e-Mola"), MKESH("mkesh", "mKesh");

    companion object {
        fun label(id: String?) = entries.find { it.id == id }?.label ?: id
    }
}

data class Parsed(
    val txId: String,
    val kind: String, // received | reversal | other
    val amount: Long, // cents
    val payerNumber: String?,
    val payerName: String?,
    val balance: Long?,
)

/** One known SMS layout. Named groups: tx, amount (required); payer, name, balance (optional). */
class Format(private val kind: String, private val regex: Regex) {
    fun match(body: String): Parsed? {
        val m = regex.find(body) ?: return null
        return Parsed(
            txId = m.groups["tx"]!!.value,
            kind = kind,
            amount = SmsParser.cents(m.groups["amount"]!!.value) ?: return null,
            payerNumber = m.groups.group("payer"),
            payerName = m.groups.group("name")?.trim(),
            balance = m.groups.group("balance")?.let(SmsParser::cents),
        )
    }

    private fun MatchGroupCollection.group(name: String) =
        runCatching { (this as MatchNamedGroupCollection)[name]?.value }.getOrNull()
}

object SmsParser {
    // ponytail: sender IDs are unconfirmed guesses; replace with the exact IDs from real SMS
    // (an exact match also makes spoofing a little harder).
    fun provider(sender: String): Provider? =
        when (sender.lowercase().filter(Char::isLetterOrDigit)) {
            "mpesa" -> Provider.MPESA
            "emola" -> Provider.EMOLA
            "mkesh" -> Provider.MKESH
            else -> null
        }

    // An SMS that matches no Format is stored as "unrecognized" and shown in the app, but not synced.
    // Add one Format per layout, with a test in RecebiTest. Whitespace and case are tolerated; the
    // date and time in the text are ignored (the phone receive time is used).
    val formats: Map<Provider, List<Format>> = mapOf(
        Provider.MPESA to listOf(
            // Confirmado {ID}. Recebeste {VALOR}MT de {NUMERO} - {NOME} aos {DATA} as {HORA}. Novo saldo M-Pesa: {SALDO}MT.
            Format(
                "received",
                Regex(
                    """Confirmado\s+(?<tx>[A-Z0-9]+)\.\s+Recebeste\s+(?<amount>[\d.,\s]+?)\s*MT\s+de\s+(?<payer>\+?[\d\s]+?)\s*-\s*(?<name>.+?)\s+aos\s+.+?Novo\s+saldo\s+M-?Pesa:\s*(?<balance>[\d.,\s]+?)\s*MT""",
                    setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
                ),
            ),
        ),
    )

    fun parse(provider: Provider, body: String): Parsed? =
        formats[provider].orEmpty().firstNotNullOfOrNull { it.match(body) }

    /** "1,500.00", "1.500,00", "1 500,00", "500" → cents. The last separator followed by exactly 2 digits is the decimal one. */
    fun cents(text: String): Long? {
        val s = text.filter { it.isDigit() || it == '.' || it == ',' }
        if (s.none(Char::isDigit)) return null
        val sep = s.indexOfLast { it == '.' || it == ',' }
        val hasDecimals = sep >= 0 && s.length - sep - 1 == 2
        val whole = (if (hasDecimals) s.substring(0, sep) else s).filter(Char::isDigit).ifEmpty { "0" }
        val frac = if (hasDecimals) s.substring(sep + 1) else "00"
        return whole.toLong() * 100 + frac.toLong()
    }
}
