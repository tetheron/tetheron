// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.contacts

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

class VCardWriterTest {
    @Test
    fun `full card has the fields docs protocol md lists`() {
        val photo = ByteArray(300) { it.toByte() }
        val card = VCardWriter.write(
            VCardWriter.Contact(
                uid = "2563i59f9e3730b8d1822",
                displayName = "Ada Lovelace",
                name = VCardWriter.Name(family = "Lovelace", given = "Ada", prefix = "Countess"),
                tels = listOf(VCardWriter.Tel("+44 20 7946 0958", listOf("CELL", "VOICE")), VCardWriter.Tel("020 7946 0000", listOf("WORK", "VOICE"))),
                emails = listOf(VCardWriter.Email("ada@example.org", listOf("HOME"))),
                photoJpeg = photo,
                starred = true,
                organisation = "Analytical Engines; Ltd",
            ),
        )
        val lines = unfold(card)
        assertEquals("BEGIN:VCARD", lines.first())
        assertEquals("END:VCARD", lines.last())
        assertTrue(lines.contains("VERSION:3.0"))
        assertTrue(lines.contains("UID:2563i59f9e3730b8d1822"))
        assertTrue(lines.contains("FN:Ada Lovelace"))
        assertTrue(lines.contains("N:Lovelace;Ada;;Countess;"))
        assertTrue(lines.contains("TEL;TYPE=CELL,VOICE:+44 20 7946 0958"))
        assertTrue(lines.contains("TEL;TYPE=WORK,VOICE:020 7946 0000"))
        assertTrue(lines.contains("EMAIL;TYPE=HOME:ada@example.org"))
        assertTrue(lines.contains("ORG:Analytical Engines\\; Ltd"))
        assertTrue(lines.contains("X-TETHER-STARRED:1"))
        val photoLine = lines.first { it.startsWith("PHOTO;ENCODING=b;TYPE=JPEG:") }
        assertEquals(Base64.getEncoder().encodeToString(photo), photoLine.substringAfter(':'))
        assertTrue("CRLF line endings", card.contains("\r\n"))
        assertFalse("no bare LF", card.replace("\r\n", "").contains("\n"))
    }

    @Test
    fun `lines are folded at 75 octets and unfold back`() {
        val long = "x".repeat(300)
        val card = VCardWriter.write(VCardWriter.Contact(uid = "u", displayName = long))
        for (line in card.split("\r\n")) assertTrue("${line.length}", line.toByteArray().size <= 75)
        assertTrue(unfold(card).contains("FN:$long"))
    }

    @Test
    fun `folding respects multibyte characters`() {
        val text = "é".repeat(100)
        val folded = VCardWriter.fold("NOTE:$text")
        for (line in folded.split("\r\n")) assertTrue(line.toByteArray().size <= 75)
        assertEquals("NOTE:$text", folded.replace("\r\n ", ""))
    }

    @Test
    fun `escaping`() {
        assertEquals("a\\,b\\;c\\\\d\\ne", VCardWriter.escape("a,b;c\\d\ne"))
        assertEquals("no newline", VCardWriter.escape("no\r newline".replace("\r ", " ")))
    }

    @Test
    fun `name is guessed when the provider has none`() {
        assertEquals(VCardWriter.Name(family = "Doe", given = "John Q."), VCardWriter.guessName("John Q. Doe"))
        assertEquals(VCardWriter.Name(given = "Cher"), VCardWriter.guessName("Cher"))
        assertEquals(VCardWriter.Name(), VCardWriter.guessName("  "))
        assertTrue(unfold(VCardWriter.write(VCardWriter.Contact("u", "Grace Hopper"))).contains("N:Hopper;Grace;;;"))
    }

    @Test
    fun `starred and photo are omitted when absent`() {
        val card = VCardWriter.write(VCardWriter.Contact("u", "Nobody", photoJpeg = ByteArray(0)))
        assertFalse(card.contains("X-TETHER-STARRED"))
        assertFalse(card.contains("PHOTO"))
    }

    @Test
    fun `type mapping`() {
        assertEquals(listOf("CELL", "VOICE"), VCardWriter.telTypes(2, null))
        assertEquals(listOf("X-GRANDMA"), VCardWriter.telTypes(0, "Grandma"))
        assertEquals(listOf("WORK"), VCardWriter.emailTypes(2, null))
    }

    private fun unfold(card: String) = card.replace("\r\n ", "").split("\r\n").filter { it.isNotEmpty() }
}
