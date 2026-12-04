// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import org.tether.proto.v1.Envelope
import java.io.DataInputStream
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream

/**
 * Wire framing per docs/reference/protocol.md: `u32` big-endian length (max 4 MiB) followed by
 * the protobuf-encoded [Envelope]. Pure JVM so it is unit-testable.
 */
object Framing {
    const val MAX_FRAME_BYTES: Int = 4 * 1024 * 1024
    private const val HEADER_BYTES = 4

    class FrameTooLargeException(size: Long) :
        IOException("frame of $size bytes exceeds the $MAX_FRAME_BYTES byte limit")

    /** Encodes [envelope] as header + body. */
    fun encode(envelope: Envelope): ByteArray {
        val body = Envelope.ADAPTER.encode(envelope)
        if (body.size > MAX_FRAME_BYTES) throw FrameTooLargeException(body.size.toLong())
        val out = ByteArray(HEADER_BYTES + body.size)
        writeU32(out, 0, body.size)
        System.arraycopy(body, 0, out, HEADER_BYTES, body.size)
        return out
    }

    /** Writes one frame and flushes. */
    fun write(out: OutputStream, envelope: Envelope) {
        out.write(encode(envelope))
        out.flush()
    }

    /**
     * Reads one frame. Returns null on a clean EOF at a frame boundary; throws on a
     * truncated frame, an oversized header or any socket error.
     */
    fun read(input: InputStream): Envelope? {
        val header = ByteArray(HEADER_BYTES)
        var got = 0
        while (got < HEADER_BYTES) {
            val n = input.read(header, got, HEADER_BYTES - got)
            if (n < 0) {
                if (got == 0) return null
                throw EOFException("stream closed mid-header")
            }
            got += n
        }
        val len = readU32(header, 0)
        if (len > MAX_FRAME_BYTES) throw FrameTooLargeException(len)
        val body = ByteArray(len.toInt())
        DataInputStream(input).readFully(body)
        return Envelope.ADAPTER.decode(body)
    }

    /** Decodes a complete buffer holding exactly one frame (helper for tests and datagrams). */
    fun decode(frame: ByteArray): Envelope {
        require(frame.size >= HEADER_BYTES) { "frame shorter than header" }
        val len = readU32(frame, 0)
        if (len > MAX_FRAME_BYTES) throw FrameTooLargeException(len)
        require(frame.size.toLong() - HEADER_BYTES == len) { "frame length mismatch" }
        return Envelope.ADAPTER.decode(frame.copyOfRange(HEADER_BYTES, frame.size))
    }

    private fun writeU32(dst: ByteArray, off: Int, v: Int) {
        dst[off] = (v ushr 24).toByte()
        dst[off + 1] = (v ushr 16).toByte()
        dst[off + 2] = (v ushr 8).toByte()
        dst[off + 3] = v.toByte()
    }

    private fun readU32(src: ByteArray, off: Int): Long =
        ((src[off].toLong() and 0xff) shl 24) or
            ((src[off + 1].toLong() and 0xff) shl 16) or
            ((src[off + 2].toLong() and 0xff) shl 8) or
            (src[off + 3].toLong() and 0xff)
}
