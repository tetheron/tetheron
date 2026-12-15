// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.tether.proto.v1.Battery
import org.tether.proto.v1.Blob
import org.tether.proto.v1.DeviceKind
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.Hello
import org.tether.proto.v1.NotificationPosted
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.EOFException

class FramingTest {

    private fun hello(seq: Long) = Envelope(
        seq = seq,
        hello = Hello(
            device_id = "ab".repeat(32),
            name = "Pixel",
            kind = DeviceKind.DEVICE_KIND_PHONE,
            protocol_version = 1,
            capabilities = listOf("battery", "notifications"),
            app_version = "0.1.0",
        ),
    )

    @Test
    fun `header is big endian length of body`() {
        val env = Envelope(seq = 1, battery = Battery(level = 50, charging = true))
        val body = Envelope.ADAPTER.encode(env)
        val frame = Framing.encode(env)
        assertEquals(body.size + 4, frame.size)
        val len = ((frame[0].toInt() and 0xff) shl 24) or ((frame[1].toInt() and 0xff) shl 16) or
            ((frame[2].toInt() and 0xff) shl 8) or (frame[3].toInt() and 0xff)
        assertEquals(body.size, len)
        assertArrayEquals(body, frame.copyOfRange(4, frame.size))
    }

    @Test
    fun `round trips several frames through a stream`() {
        val out = ByteArrayOutputStream()
        val frames = listOf(
            hello(1),
            Envelope(seq = 2, battery = Battery(level = 87, charging = false, low = false)),
            Envelope(
                seq = 3,
                notification_posted = NotificationPosted(
                    key = "0|com.example|1|null|10001", package_ = "com.example", title = "Hi", text = "There",
                    when_ms = 1_700_000_000_000L, actions = emptyList(),
                ),
            ),
            Envelope(seq = 4, blob = Blob(hash = "ff".repeat(32), mime = "image/png", data_ = ByteArray(1000) { it.toByte() }.toByteString())),
        )
        frames.forEach { Framing.write(out, it) }
        val input = ByteArrayInputStream(out.toByteArray())
        for (expected in frames) {
            val got = Framing.read(input)
            assertNotNull(got)
            assertEquals(expected, got)
        }
        assertNull("clean EOF at a frame boundary yields null", Framing.read(input))
    }

    @Test
    fun `seq is preserved`() {
        val frame = Framing.encode(Envelope(seq = 123456789012L, ping = org.tether.proto.v1.Ping(ts_ms = 5)))
        assertEquals(123456789012L, Framing.decode(frame).seq)
    }

    @Test
    fun `rejects frames above 4 MiB`() {
        val header = byteArrayOf(0x00, 0x40, 0x00, 0x01) // 4 MiB + 1
        assertThrows(Framing.FrameTooLargeException::class.java) {
            Framing.read(ByteArrayInputStream(header + ByteArray(16)))
        }
        val huge = byteArrayOf(0x7f, 0x00, 0x00, 0x00)
        assertThrows(Framing.FrameTooLargeException::class.java) { Framing.decode(huge) }
    }

    @Test
    fun `accepts a frame of exactly 4 MiB`() {
        val payload = ByteArray(Framing.MAX_FRAME_BYTES - 16)
        val env = Envelope(seq = 1, blob = Blob(hash = "x", data_ = payload.toByteString()))
        val frame = Framing.encode(env)
        assertEquals(env, Framing.decode(frame))
    }

    @Test
    fun `untrusted limit is 64 KiB and is checked before the body is read`() {
        val header = byteArrayOf(0x00, 0x01, 0x00, 0x01) // 64 KiB + 1
        val input = CountingStream(header + ByteArray(70_000))
        assertThrows(Framing.FrameTooLargeException::class.java) { Framing.read(input, Protocol.MAX_FRAME_UNTRUSTED) }
        assertEquals("only the header was consumed", 4, input.consumed)
        // The same frame is fine for a trusted peer (it then fails to parse, which is not the point here).
        assertEquals(64 * 1024, Protocol.MAX_FRAME_UNTRUSTED)
        assertEquals(4 * 1024 * 1024, Protocol.MAX_FRAME_TRUSTED)
    }

    @Test
    fun `a frame of exactly 64 KiB passes the untrusted limit`() {
        val env = Envelope(seq = 1, blob = Blob(hash = "x", data_ = ByteArray(Protocol.MAX_FRAME_UNTRUSTED - 14).toByteString()))
        val frame = Framing.encode(env)
        assertEquals(Protocol.MAX_FRAME_UNTRUSTED + 4, frame.size)
        assertEquals(env, Framing.read(ByteArrayInputStream(frame), Protocol.MAX_FRAME_UNTRUSTED))
    }

    @Test
    fun `body buffer grows with the bytes that arrive, not with the announced length`() {
        // Announces 4 MiB, delivers 100 bytes, then ends.
        val input = CountingStream(ByteArray(100))
        assertThrows(EOFException::class.java) { Framing.readBody(input, Framing.MAX_FRAME_BYTES) }
        assertTrue("first allocation is at most 64 KiB, was ${input.largestRequest}", input.largestRequest <= Framing.INITIAL_BUFFER_BYTES)

        // Delivers 200 KiB of the announced 4 MiB: the buffer has doubled twice, no more.
        val partial = CountingStream(ByteArray(200 * 1024))
        assertThrows(EOFException::class.java) { Framing.readBody(partial, Framing.MAX_FRAME_BYTES) }
        assertTrue("buffer stayed near what arrived, was ${partial.largestBuffer}", partial.largestBuffer <= 256 * 1024)
    }

    @Test
    fun `large frame survives being delivered in small pieces`() {
        val payload = ByteArray(1_000_000) { (it % 251).toByte() }
        val env = Envelope(seq = 9, blob = Blob(hash = "h", data_ = payload.toByteString()))
        val got = Framing.read(CountingStream(Framing.encode(env), chunk = 1_000))
        assertEquals(env, got)
        assertArrayEquals(payload, Framing.readBody(CountingStream(payload, chunk = 777), payload.size))
        assertEquals(0, Framing.readBody(ByteArrayInputStream(ByteArray(0)), 0).size)
    }

    /** Hands out at most [chunk] bytes per read and records what the reader asked for. */
    private class CountingStream(private val data: ByteArray, private val chunk: Int = Int.MAX_VALUE) : java.io.InputStream() {
        var consumed = 0
        var largestRequest = 0
        var largestBuffer = 0
        override fun read(): Int = if (consumed < data.size) data[consumed++].toInt() and 0xff else -1
        override fun read(b: ByteArray, off: Int, len: Int): Int {
            largestRequest = maxOf(largestRequest, len)
            largestBuffer = maxOf(largestBuffer, b.size)
            if (consumed >= data.size) return -1
            val n = minOf(len, chunk, data.size - consumed)
            System.arraycopy(data, consumed, b, off, n)
            consumed += n
            return n
        }
    }

    @Test
    fun `truncated frame throws EOF`() {
        val frame = Framing.encode(hello(1))
        assertThrows(EOFException::class.java) {
            Framing.read(ByteArrayInputStream(frame.copyOf(frame.size - 3)))
        }
        assertThrows(EOFException::class.java) {
            Framing.read(ByteArrayInputStream(frame.copyOf(2)))
        }
    }

    @Test
    fun `unpaired allow-list matches the spec`() {
        assertEquals(true, Protocol.isAllowedUnpaired(hello(1)))
        assertEquals(true, Protocol.isAllowedUnpaired(Envelope(seq = 1, ping = org.tether.proto.v1.Ping())))
        assertEquals(true, Protocol.isAllowedUnpaired(Envelope(seq = 1, pair_request = org.tether.proto.v1.PairRequest())))
        assertEquals(true, Protocol.isAllowedUnpaired(Envelope(seq = 1, pair_response = org.tether.proto.v1.PairResponse())))
        assertEquals(true, Protocol.isAllowedUnpaired(Envelope(seq = 1, pair_reveal = org.tether.proto.v1.PairReveal())))
        assertEquals(true, Protocol.isAllowedUnpaired(Envelope(seq = 1, pair_confirm = org.tether.proto.v1.PairConfirm())))
        assertEquals(true, Protocol.isAllowedUnpaired(Envelope(seq = 1, pair_reject = org.tether.proto.v1.PairReject(reason = "user"))))
        assertEquals(false, Protocol.isAllowedUnpaired(Envelope(seq = 1, battery = Battery())))
        // Unpair is allowed on unpaired sessions (docs/reference/protocol.md verification rule 3, "Stale trust").
        assertEquals(true, Protocol.isAllowedUnpaired(Envelope(seq = 1, unpair = org.tether.proto.v1.Unpair())))
        assertEquals(false, Protocol.isAllowedUnpaired(Envelope(seq = 1, disconnect = org.tether.proto.v1.Disconnect(reason = "user"))))
        assertEquals(false, Protocol.isAllowedUnpaired(Envelope(seq = 1, blob_request = org.tether.proto.v1.BlobRequest(hash = "a"))))
    }
}
