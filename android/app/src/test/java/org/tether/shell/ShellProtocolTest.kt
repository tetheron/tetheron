// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import org.tether.proto.v1.InputEvent
import org.tether.proto.v1.InputKey
import org.tether.proto.v1.InputAction
import org.tether.proto.v1.MirrorMeta
import org.tether.proto.v1.ShellChannel
import org.tether.proto.v1.ShellConnect
import org.tether.proto.v1.ShellEnvelope
import org.tether.proto.v1.ShellHello
import org.tether.proto.v1.VideoCodec
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.IOException

class ShellProtocolTest {

    @Test
    fun `frame is big endian length plus envelope`() {
        val env = ShellEnvelope(connect = ShellConnect(token = "abc", channel = ShellChannel.SHELL_CHANNEL_CONTROL))
        val body = ShellEnvelope.ADAPTER.encode(env)
        val frame = ShellProtocol.encodeFrame(env)
        assertEquals(body.size + 4, frame.size)
        assertArrayEquals(byteArrayOf(0, 0, 0, body.size.toByte()), frame.copyOfRange(0, 4))
        assertArrayEquals(body, frame.copyOfRange(4, frame.size))
    }

    @Test
    fun `connect frame bytes are stable`() {
        // connect{token="t", channel=MIRROR, ref_id="m1"}: 0a 09 | 0a 01 74 | 10 02 | 1a 02 6d 31
        val env = ShellEnvelope(
            connect = ShellConnect(token = "t", channel = ShellChannel.SHELL_CHANNEL_MIRROR, ref_id = "m1"),
        )
        val expected = byteArrayOf(0, 0, 0, 11, 0x0a, 9, 0x0a, 1, 0x74, 0x10, 2, 0x1a, 2, 0x6d, 0x31)
        assertArrayEquals(expected, ShellProtocol.encodeFrame(env))
    }

    @Test
    fun `frames round trip back to back`() {
        val first = ShellEnvelope(connect = ShellConnect(token = "tok", channel = ShellChannel.SHELL_CHANNEL_CONTROL))
        val second = ShellEnvelope(
            hello = ShellHello(protocol = 1, sdk = 36, abilities = listOf("mirror.main", "grants"), display_width = 1080),
        )
        val out = ByteArrayOutputStream()
        out.write(ShellProtocol.encodeFrame(first))
        out.write(ShellProtocol.encodeFrame(second))
        val input = ByteArrayInputStream(out.toByteArray())
        assertEquals(first, ShellProtocol.readFrame(input))
        assertEquals(second, ShellProtocol.readFrame(input))
        assertThrows(EOFException::class.java) { ShellProtocol.readFrame(input) }
    }

    @Test
    fun `oversized and truncated frames are rejected`() {
        val tooBig = byteArrayOf(0, 0x10, 0, 1) // 1 MiB + 1
        assertThrows(IOException::class.java) { ShellProtocol.readFrame(ByteArrayInputStream(tooBig)) }
        val negative = byteArrayOf(0xff.toByte(), 0xff.toByte(), 0xff.toByte(), 0xff.toByte())
        assertThrows(IOException::class.java) { ShellProtocol.readFrame(ByteArrayInputStream(negative)) }
        val truncated = byteArrayOf(0, 0, 0, 5, 1, 2)
        assertThrows(EOFException::class.java) { ShellProtocol.readFrame(ByteArrayInputStream(truncated)) }
    }

    @Test
    fun `meta record is kind 1 with length`() {
        val meta = MirrorMeta(codec = VideoCodec.VIDEO_CODEC_H264, width = 1080, height = 2340, rotation = 1)
        val payload = MirrorMeta.ADAPTER.encode(meta)
        val record = ShellProtocol.encodeRecord(ShellProtocol.KIND_META, payload)
        assertEquals(1, record[0].toInt())
        assertArrayEquals(byteArrayOf(0, 0, 0, payload.size.toByte()), record.copyOfRange(1, 5))
        val back = ShellProtocol.readRecord(ByteArrayInputStream(record))
        assertEquals(ShellProtocol.KIND_META, back.kind)
        assertEquals(meta, MirrorMeta.ADAPTER.decode(back.payload))
    }

    @Test
    fun `video header carries pts and flags in front of annex b data`() {
        val nal = byteArrayOf(0, 0, 0, 1, 0x65, 0x11, 0x22)
        val packet = ByteArray(ShellProtocol.RECORD_HEADER + ShellProtocol.VIDEO_HEADER + nal.size)
        val pts = 0x0102030405060708L
        ShellProtocol.putVideoHeader(packet, 0, pts, ShellProtocol.FLAG_KEY_FRAME, nal.size)
        System.arraycopy(nal, 0, packet, 14, nal.size)
        val expectedHeader = byteArrayOf(
            2, // kind
            0, 0, 0, 16, // 9 + 7
            1, 2, 3, 4, 5, 6, 7, 8, // pts, big endian
            2, // flags: key frame
        )
        assertArrayEquals(expectedHeader, packet.copyOfRange(0, 14))

        val record = ShellProtocol.readRecord(ByteArrayInputStream(packet), maxLength = 1 shl 24)
        assertEquals(ShellProtocol.KIND_VIDEO, record.kind)
        assertEquals(ShellProtocol.VIDEO_HEADER + nal.size, record.payload.size)
        assertArrayEquals(nal, record.payload.copyOfRange(ShellProtocol.VIDEO_HEADER, record.payload.size))
    }

    @Test
    fun `config packet sets bit 0`() {
        val packet = ByteArray(14)
        ShellProtocol.putVideoHeader(packet, 0, 0, ShellProtocol.FLAG_CONFIG, 0)
        assertEquals(1, packet[13].toInt())
        assertEquals(9, packet[4].toInt())
    }

    @Test
    fun `input record round trips and oversized records are rejected`() {
        val event = InputEvent(key = InputKey(action = InputAction.INPUT_ACTION_DOWN, keycode = 3))
        val record = ShellProtocol.encodeRecord(ShellProtocol.KIND_INPUT, InputEvent.ADAPTER.encode(event))
        val back = ShellProtocol.readRecord(ByteArrayInputStream(record))
        assertEquals(ShellProtocol.KIND_INPUT, back.kind)
        assertEquals(event, InputEvent.ADAPTER.decode(back.payload))

        val huge = byteArrayOf(3, 0, 0x20, 0, 0) // 2 MiB
        assertThrows(IOException::class.java) { ShellProtocol.readRecord(ByteArrayInputStream(huge)) }
        assertThrows(EOFException::class.java) { ShellProtocol.readRecord(ByteArrayInputStream(byteArrayOf(3, 0, 0))) }
    }

    @Test
    fun `audio packet uses the same record header`() {
        val opus = byteArrayOf(0x78, 1, 2, 3)
        val packet = ByteArray(14 + opus.size)
        ShellProtocol.putAudioHeader(packet, 0, 1_000_000, 0, opus.size)
        assertArrayEquals(byteArrayOf(2, 0, 0, 0, 13, 0, 0, 0, 0, 0, 0x0f, 0x42, 0x40, 0), packet.copyOfRange(0, 14))
        val config = ByteArray(14)
        ShellProtocol.putAudioHeader(config, 0, 0, ShellProtocol.FLAG_CONFIG, 19)
        assertEquals(1, config[13].toInt())
        assertEquals(28, config[4].toInt())
    }
}
