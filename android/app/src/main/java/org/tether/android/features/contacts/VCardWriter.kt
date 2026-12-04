// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.contacts

import java.util.Base64

/**
 * vCard 3.0 export (RFC 2426) as docs/reference/protocol.md "Contacts" specifies: `FN`, `N`,
 * `TEL;TYPE=…`, `EMAIL;TYPE=…`, `PHOTO;ENCODING=b;TYPE=JPEG`, `X-TETHER-STARRED:1`.
 * Pure Kotlin so it is unit-testable.
 */
object VCardWriter {
    data class Name(val family: String = "", val given: String = "", val middle: String = "", val prefix: String = "", val suffix: String = "")
    data class Tel(val number: String, val types: List<String>)
    data class Email(val address: String, val types: List<String>)
    data class Contact(
        val uid: String,
        val displayName: String,
        val name: Name? = null,
        val tels: List<Tel> = emptyList(),
        val emails: List<Email> = emptyList(),
        val photoJpeg: ByteArray? = null,
        val starred: Boolean = false,
        val organisation: String = "",
        val note: String = "",
    )

    fun write(c: Contact): String {
        val sb = StringBuilder()
        fun line(s: String) = sb.append(fold(s)).append("\r\n")
        line("BEGIN:VCARD")
        line("VERSION:3.0")
        line("UID:${escape(c.uid)}")
        line("FN:${escape(c.displayName)}")
        val n = c.name ?: guessName(c.displayName)
        line("N:${escape(n.family)};${escape(n.given)};${escape(n.middle)};${escape(n.prefix)};${escape(n.suffix)}")
        for (t in c.tels) {
            val types = t.types.filter { it.isNotBlank() }.joinToString(",") { it.uppercase() }
            line(if (types.isEmpty()) "TEL:${escape(t.number)}" else "TEL;TYPE=$types:${escape(t.number)}")
        }
        for (e in c.emails) {
            val types = e.types.filter { it.isNotBlank() }.joinToString(",") { it.uppercase() }
            line(if (types.isEmpty()) "EMAIL:${escape(e.address)}" else "EMAIL;TYPE=$types:${escape(e.address)}")
        }
        if (c.organisation.isNotBlank()) line("ORG:${escape(c.organisation)}")
        if (c.note.isNotBlank()) line("NOTE:${escape(c.note)}")
        c.photoJpeg?.takeIf { it.isNotEmpty() }?.let { photo ->
            line("PHOTO;ENCODING=b;TYPE=JPEG:${Base64.getEncoder().encodeToString(photo)}")
        }
        if (c.starred) line("X-TETHER-STARRED:1")
        line("END:VCARD")
        return sb.toString()
    }

    /** RFC 2426 text escaping: backslash, comma, semicolon and newlines. */
    fun escape(s: String): String {
        val sb = StringBuilder(s.length + 8)
        for (ch in s) {
            when (ch) {
                '\\' -> sb.append("\\\\")
                ',' -> sb.append("\\,")
                ';' -> sb.append("\\;")
                '\n' -> sb.append("\\n")
                '\r' -> Unit
                else -> sb.append(ch)
            }
        }
        return sb.toString()
    }

    /** Folds lines longer than 75 octets with CRLF + single space (RFC 2426 §2.6). */
    fun fold(line: String): String {
        val bytes = line.toByteArray(Charsets.UTF_8)
        if (bytes.size <= 75) return line
        val sb = StringBuilder(line.length + line.length / 70 * 3)
        var count = 0
        var first = true
        var i = 0
        while (i < line.length) {
            val cp = line.codePointAt(i)
            val len = Character.charCount(cp)
            val w = String(Character.toChars(cp)).toByteArray(Charsets.UTF_8).size
            val limit = if (first) 75 else 74
            if (count + w > limit) {
                sb.append("\r\n ")
                count = 0
                first = false
            }
            sb.appendCodePoint(cp)
            count += w
            i += len
        }
        return sb.toString()
    }

    /** Last token as family name, the rest as given, when the provider has no structured name. */
    fun guessName(display: String): Name {
        val parts = display.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
        return when (parts.size) {
            0 -> Name()
            1 -> Name(given = parts[0])
            else -> Name(family = parts.last(), given = parts.dropLast(1).joinToString(" "))
        }
    }

    /** ContactsContract phone type → vCard TYPE tokens. */
    fun telTypes(type: Int, label: String?): List<String> = when (type) {
        1 -> listOf("HOME", "VOICE")
        2 -> listOf("CELL", "VOICE")
        3 -> listOf("WORK", "VOICE")
        4 -> listOf("WORK", "FAX")
        5 -> listOf("HOME", "FAX")
        6 -> listOf("PAGER")
        7 -> listOf("VOICE")
        9 -> listOf("CAR", "VOICE")
        10 -> listOf("WORK", "VOICE", "PREF")
        12 -> listOf("MSG")
        13 -> listOf("FAX")
        17 -> listOf("WORK", "CELL")
        18 -> listOf("WORK", "PAGER")
        0 -> label?.takeIf { it.isNotBlank() }?.let { listOf("X-" + it.uppercase().replace(Regex("[^A-Z0-9]"), "-")) } ?: listOf("VOICE")
        else -> listOf("VOICE")
    }

    /** ContactsContract e-mail type → vCard TYPE tokens. */
    fun emailTypes(type: Int, label: String?): List<String> = when (type) {
        1 -> listOf("HOME")
        2 -> listOf("WORK")
        4 -> listOf("CELL")
        0 -> label?.takeIf { it.isNotBlank() }?.let { listOf("X-" + it.uppercase().replace(Regex("[^A-Z0-9]"), "-")) } ?: listOf("INTERNET")
        else -> listOf("INTERNET")
    }
}
