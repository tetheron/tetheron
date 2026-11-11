// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.messages

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream

/** Decodes the encoder's output with an independent minimal WSP reader. */
class MmsPduEncoderTest {

    private class Reader(val b: ByteArray) {
        var pos = 0
        fun u8() = b[pos++].toInt() and 0xFF
        fun peek() = b[pos].toInt() and 0xFF
        fun uintvar(): Int {
            var v = 0
            while (true) {
                val x = u8()
                v = (v shl 7) or (x and 0x7F)
                if (x and 0x80 == 0) return v
            }
        }
        fun valueLength(): Int {
            val f = u8()
            return if (f <= 30) f else { require(f == 0x1F); uintvar() }
        }
        fun textString(): String {
            if (peek() == 0x7F) pos++
            val start = pos
            while (b[pos].toInt() != 0) pos++
            val s = String(b, start, pos - start, Charsets.UTF_8)
            pos++
            return s
        }
        fun encodedString(): String {
            val f = peek()
            if (f in 0x20..0x7F) return textString()
            val len = valueLength()
            val end = pos + len
            val charset = u8()
            require(charset == 0xEA) { "charset $charset" }
            val s = textString()
            require(pos == end)
            return s
        }
        fun longInteger(): Long {
            val n = u8()
            var v = 0L
            repeat(n) { v = (v shl 8) or u8().toLong() }
            return v
        }
    }

    private fun parseHeaders(r: Reader): MutableMap<Int, Any> {
        val headers = LinkedHashMap<Int, Any>()
        while (true) {
            val h = r.u8()
            when (h) {
                0x8C, 0x8D, 0x8A, 0x8F, 0x86, 0x90 -> headers[h] = r.u8()
                0x98 -> headers[h] = r.textString()
                0x85 -> headers[h] = r.longInteger()
                0x89 -> {
                    val len = r.valueLength()
                    val end = r.pos + len
                    val token = r.u8()
                    headers[h] = if (token == 0x81) "insert-address-token" else r.encodedString()
                    assertEquals(end, r.pos)
                }
                0x97 -> {
                    @Suppress("UNCHECKED_CAST")
                    (headers.getOrPut(h) { ArrayList<String>() } as ArrayList<String>).add(r.encodedString())
                }
                0x96 -> headers[h] = r.encodedString()
                0x84 -> {
                    val len = r.valueLength()
                    val end = r.pos + len
                    val media = r.u8()
                    val params = HashMap<Int, String>()
                    while (r.pos < end) {
                        val p = r.u8()
                        params[p] = r.textString()
                    }
                    headers[h] = media to params
                    return headers // body follows
                }
                else -> error("unexpected header 0x%02x at ${r.pos - 1}".format(h))
            }
        }
    }

    private class DecodedPart(val contentType: String, val params: Map<Int, String>, val contentId: String?, val location: String?, val data: ByteArray)

    private fun parseParts(r: Reader): List<DecodedPart> {
        val n = r.uintvar()
        val parts = ArrayList<DecodedPart>()
        repeat(n) {
            val headersLen = r.uintvar()
            val dataLen = r.uintvar()
            val headersEnd = r.pos + headersLen
            val ctLen = r.valueLength()
            val ctEnd = r.pos + ctLen
            val ct = if (r.peek() >= 0x80) WELL_KNOWN.getValue(r.u8() and 0x7F) else r.textString()
            val params = HashMap<Int, String>()
            while (r.pos < ctEnd) {
                val p = r.u8()
                params[p] = if (p == 0x81) "charset:${r.u8()}" else r.textString()
            }
            assertEquals(ctEnd, r.pos)
            var cid: String? = null
            var loc: String? = null
            while (r.pos < headersEnd) {
                when (r.u8()) {
                    0xC0 -> { assertEquals(0x22, r.u8()); cid = r.textString() }
                    0x8E -> loc = r.textString()
                    else -> error("unknown part header")
                }
            }
            assertEquals(headersEnd, r.pos)
            val data = r.b.copyOfRange(r.pos, r.pos + dataLen)
            r.pos += dataLen
            parts += DecodedPart(ct, params, cid, loc, data)
        }
        return parts
    }

    @Test
    fun `send request round trips through an independent decoder`() {
        val image = ByteArray(5000) { it.toByte() }
        val req = MmsPduEncoder.SendRequest(
            transactionId = "T123",
            to = listOf("+1 (555) 010-9999", "bob@example.com"),
            subject = "Héllo",
            parts = listOf(
                MmsPduEncoder.Part("text/plain", "text_0.txt", "Hi there".toByteArray(), contentId = "text_0", charsetUtf8 = true),
                MmsPduEncoder.Part("image/jpeg", "photo.jpg", image, contentId = "part_0"),
                MmsPduEncoder.Part("video/mp4", "clip.mp4", ByteArray(10), contentId = "part_1"),
            ),
            dateSeconds = 1_700_000_000L,
        )
        val pdu = MmsPduEncoder.encode(req)
        val r = Reader(pdu)
        val headers = parseHeaders(r)
        assertEquals(0x80, headers[0x8C]) // m-send-req
        assertEquals("T123", headers[0x98])
        assertEquals(0x92, headers[0x8D])
        assertEquals(1_700_000_000L, headers[0x85])
        assertEquals("insert-address-token", headers[0x89])
        assertEquals(listOf("+15550109999/TYPE=PLMN", "bob@example.com"), headers[0x97])
        assertEquals("Héllo", headers[0x96])
        val ct = headers[0x84] as Pair<*, *>
        val media = ct.first as Int
        @Suppress("UNCHECKED_CAST")
        val params = ct.second as Map<Int, String>
        assertEquals(0xB3, media) // multipart.related
        assertEquals("application/smil", params[0x89])
        assertEquals("<smil>", params[0x8A])

        val parts = parseParts(r)
        assertEquals(pdu.size, r.pos)
        assertEquals(4, parts.size)
        assertEquals("application/smil", parts[0].contentType)
        assertEquals("<smil>", parts[0].contentId) // Content-ID keeps its angle brackets on the wire
        assertEquals("smil.xml", parts[0].location)
        assertTrue(String(parts[0].data).contains("src=\"photo.jpg\""))
        assertTrue(String(parts[0].data).contains("<video src=\"clip.mp4\""))
        assertEquals("text/plain", parts[1].contentType)
        assertEquals("charset:234", parts[1].params[0x81]) // 0x80 | 106
        assertEquals("text_0.txt", parts[1].params[0x85])
        assertArrayEquals("Hi there".toByteArray(), parts[1].data)
        assertEquals("image/jpeg", parts[2].contentType)
        assertArrayEquals(image, parts[2].data)
        assertEquals("<part_0>", parts[2].contentId)
        assertEquals("video/mp4", parts[3].contentType) // extension media as text-string
    }

    @Test
    fun `mixed body without smil`() {
        val pdu = MmsPduEncoder.encode(
            MmsPduEncoder.SendRequest("t", listOf("5550100"), parts = listOf(MmsPduEncoder.Part("text/plain", "a.txt", "x".toByteArray(), charsetUtf8 = true)), withSmil = false),
        )
        val r = Reader(pdu)
        val headers = parseHeaders(r)
        val ct = headers[0x84] as Pair<*, *>
        val media = ct.first as Int
        @Suppress("UNCHECKED_CAST")
        val params = ct.second as Map<Int, String>
        assertEquals(0xA3, media)
        assertTrue(params.isEmpty())
        assertEquals(1, parseParts(r).size)
    }

    @Test
    fun `wsp primitives`() {
        fun bytes(block: (ByteArrayOutputStream) -> Unit) = ByteArrayOutputStream().also(block).toByteArray()
        assertArrayEquals(byteArrayOf(0x05), bytes { MmsPduEncoder.writeUintvar(it, 5) })
        assertArrayEquals(byteArrayOf(0x81.toByte(), 0x00), bytes { MmsPduEncoder.writeUintvar(it, 128) })
        assertArrayEquals(byteArrayOf(0xC0.toByte(), 0x00), bytes { MmsPduEncoder.writeUintvar(it, 8192) })
        assertArrayEquals(byteArrayOf(30), bytes { MmsPduEncoder.writeValueLength(it, 30) })
        assertArrayEquals(byteArrayOf(0x1F, 31), bytes { MmsPduEncoder.writeValueLength(it, 31) })
        assertArrayEquals(byteArrayOf(0x1F, 0x82.toByte(), 0x00), bytes { MmsPduEncoder.writeValueLength(it, 256) })
        assertArrayEquals(byteArrayOf(0x01, 0x7F), bytes { MmsPduEncoder.writeLongInteger(it, 127) })
        assertArrayEquals(byteArrayOf(0x02, 0x01, 0x00), bytes { MmsPduEncoder.writeLongInteger(it, 256) })
        assertArrayEquals("abc\u0000".toByteArray(), bytes { MmsPduEncoder.writeTextString(it, "abc") })
        // First byte ≥ 0x80 gets the 0x7F quote.
        val quoted = bytes { MmsPduEncoder.writeTextString(it, "é") }
        assertEquals(0x7F, quoted[0].toInt())
        assertArrayEquals("\"<x>\u0000".toByteArray(), bytes { MmsPduEncoder.writeQuotedString(it, "<x>") })
        // Encoded-string with non-ASCII: value-length, charset 0xEA, text, NUL.
        val enc = MmsPduEncoder.encodedString("é")
        assertEquals(0xEA, enc[1].toInt() and 0xFF)
        assertEquals(enc.size - 1, enc[0].toInt())
    }

    @Test
    fun `addresses get the PLMN suffix only when numeric`() {
        assertEquals("+4915112345678/TYPE=PLMN", MmsPduEncoder.toAddress("+49 151 1234 5678"))
        assertEquals("someone@example.org", MmsPduEncoder.toAddress("someone@example.org"))
    }

    private companion object {
        val WELL_KNOWN = mapOf(0x03 to "text/plain", 0x07 to "text/x-vcard", 0x1D to "image/gif", 0x1E to "image/jpeg", 0x20 to "image/png")
    }
}
