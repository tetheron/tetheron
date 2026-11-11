// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.messages

/**
 * Phone-number / sender-id normalisation for the wire and for matching provider rows.
 * Pure Kotlin (no `PhoneNumberUtils`) so it is unit-testable.
 */
object Addresses {
    /** Insert-address-token the MMS provider stores for our own number in `addr` rows. */
    const val INSERT_ADDRESS_TOKEN = "insert-address-token"

    private val NUMBER_NOISE = Regex("[\\s().\\-]")
    private val PLMN_SUFFIX = Regex("/TYPE=PLMN$", RegexOption.IGNORE_CASE)

    /**
     * Wire form: numbers lose formatting characters but keep a leading `+`; alphanumeric
     * sender ids (e.g. "JM-PHONPE-S") and e-mail addresses are only trimmed.
     */
    fun forWire(raw: String?): String {
        if (raw == null) return ""
        val s = raw.trim().replace(PLMN_SUFFIX, "")
        if (s.isEmpty()) return ""
        return if (looksNumeric(s)) {
            val stripped = NUMBER_NOISE.replace(s, "")
            val plus = stripped.startsWith("+")
            val digits = stripped.filter { it.isDigit() || it == '*' || it == '#' }
            if (plus) "+$digits" else digits
        } else s
    }

    /** True when [s] is a dialable number (digits with optional +, formatting and a PLMN suffix). */
    fun looksNumeric(s: String): Boolean {
        val t = s.trim().replace(PLMN_SUFFIX, "")
        if (t.isEmpty()) return false
        val body = NUMBER_NOISE.replace(t, "").removePrefix("+")
        return body.isNotEmpty() && body.all { it.isDigit() || it == '*' || it == '#' }
    }

    /** Comparable key: last 10 digits for long numbers (country-code agnostic), the full digits otherwise, upper case for ids. */
    fun key(raw: String?): String {
        val w = forWire(raw)
        if (w.isEmpty()) return ""
        if (!looksNumeric(w)) return w.uppercase()
        val digits = w.removePrefix("+")
        return if (digits.length > 10) digits.takeLast(10) else digits
    }

    /** Loose equality for matching a sent message row to the address the desktop asked for. */
    fun same(a: String?, b: String?): Boolean {
        val ka = key(a)
        val kb = key(b)
        if (ka.isEmpty() || kb.isEmpty()) return false
        if (ka == kb) return true
        if (!looksNumeric(ka) || !looksNumeric(kb)) return false
        val shorter = if (ka.length < kb.length) ka else kb
        val longer = if (ka.length < kb.length) kb else ka
        return shorter.length >= 7 && longer.endsWith(shorter)
    }

    /** Distinct wire addresses, dropping our own placeholder and blanks, keeping order. */
    fun distinct(raw: Iterable<String?>): List<String> {
        val seen = HashSet<String>()
        val out = ArrayList<String>()
        for (r in raw) {
            val w = forWire(r)
            if (w.isEmpty() || w.equals(INSERT_ADDRESS_TOKEN, ignoreCase = true)) continue
            if (seen.add(key(w))) out += w
        }
        return out
    }
}
