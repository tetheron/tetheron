// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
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
        assertEquals(true, Protocol.isAllowedUnpaired(Envelope(seq = 1, pair_reject = org.tether.proto.v1.PairReject(reason = "user"))))
        assertEquals(false, Protocol.isAllowedUnpaired(Envelope(seq = 1, battery = Battery())))
        // Unpair is allowed on unpaired sessions (docs/reference/protocol.md verification rule 3, "Stale trust").
        assertEquals(true, Protocol.isAllowedUnpaired(Envelope(seq = 1, unpair = org.tether.proto.v1.Unpair())))
        assertEquals(false, Protocol.isAllowedUnpaired(Envelope(seq = 1, disconnect = org.tether.proto.v1.Disconnect(reason = "user"))))
        assertEquals(false, Protocol.isAllowedUnpaired(Envelope(seq = 1, blob_request = org.tether.proto.v1.BlobRequest(hash = "a"))))
    }
}
