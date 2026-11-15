// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder

class OpusConfigTest {
    // OpusHead, version 1, 2 channels, pre-skip 312, 48000 Hz, gain 0, mapping family 0.
    private val head = "OpusHead".toByteArray() + byteArrayOf(1, 2, 0x38, 0x01, 0x80.toByte(), 0xbb.toByte(), 0, 0, 0, 0, 0)

    private fun block(marker: String, payload: ByteArray): ByteArray =
        marker.toByteArray() + ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putLong(payload.size.toLong()).array() + payload

    @Test
    fun `head is cut out of the android config buffer`() {
        val config = block("AOPUSHDR", head) + block("AOPUSDLY", ByteArray(8)) + block("AOPUSPRL", ByteArray(8))
        assertArrayEquals(head, OpusConfig.extractHead(config))
    }

    @Test
    fun `offset and length are honoured`() {
        val config = byteArrayOf(9, 9, 9) + block("AOPUSHDR", head) + byteArrayOf(7)
        assertArrayEquals(head, OpusConfig.extractHead(config, 3, config.size - 4))
    }

    @Test
    fun `a bare head passes through`() {
        assertArrayEquals(head, OpusConfig.extractHead(head))
    }

    @Test
    fun `other buffers are rejected`() {
        assertNull(OpusConfig.extractHead(block("AOPUSDLY", ByteArray(8))))
        assertNull(OpusConfig.extractHead(ByteArray(0)))
        assertNull(OpusConfig.extractHead("AOPUSHDR".toByteArray()))
        // Length runs past the buffer.
        val lying = "AOPUSHDR".toByteArray() +
            ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putLong(4000).array() + head
        assertNull(OpusConfig.extractHead(lying))
        // Marker present but the payload is not an identification header.
        assertNull(OpusConfig.extractHead(block("AOPUSHDR", "NotAHead-----------".toByteArray())))
        // Negative length (top bit set).
        val negative = "AOPUSHDR".toByteArray() + ByteArray(8) { 0xff.toByte() } + head
        assertNull(OpusConfig.extractHead(negative))
    }
}
