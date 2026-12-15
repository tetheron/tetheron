// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import org.tether.proto.v1.Envelope
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream

/**
 * Wire framing per docs/reference/protocol.md: `u32` big-endian length (max 4 MiB; 64 KiB
 * while the peer is not trusted, see "Limits before pairing") followed by the
 * protobuf-encoded [Envelope]. Pure JVM so it is unit-testable.
 */
object Framing {
    const val MAX_FRAME_BYTES: Int = 4 * 1024 * 1024
    private const val HEADER_BYTES = 4

    /** First allocation for a frame body; the buffer grows only as bytes actually arrive. */
    const val INITIAL_BUFFER_BYTES: Int = 64 * 1024

    class FrameTooLargeException(size: Long, limit: Int = MAX_FRAME_BYTES) :
        IOException("frame of $size bytes exceeds the $limit byte limit")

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
     * Reads one frame of at most [maxFrameBytes]. Returns null on a clean EOF at a frame
     * boundary; throws on a truncated frame, an oversized header or any socket error.
     *
     * The announced length is checked before anything is allocated, and the body buffer
     * starts at [INITIAL_BUFFER_BYTES] and doubles only once it is full, so a peer that
     * announces 4 MiB and sends nothing costs 64 KiB, not 4 MiB.
     */
    fun read(input: InputStream, maxFrameBytes: Int = MAX_FRAME_BYTES): Envelope? {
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
        val announced = readU32(header, 0)
        val limit = maxFrameBytes.coerceIn(0, MAX_FRAME_BYTES)
        if (announced > limit) throw FrameTooLargeException(announced, limit)
        val body = readBody(input, announced.toInt())
        return Envelope.ADAPTER.decode(body)
    }

    /** Reads exactly [len] bytes, growing the buffer as data arrives. Visible for tests. */
    internal fun readBody(input: InputStream, len: Int, initial: Int = INITIAL_BUFFER_BYTES): ByteArray {
        var buf = ByteArray(minOf(len, initial))
        var got = 0
        while (got < len) {
            if (got == buf.size) buf = buf.copyOf(minOf(len.toLong(), buf.size.toLong() * 2).toInt())
            val n = input.read(buf, got, buf.size - got)
            if (n < 0) throw EOFException("stream closed mid-frame")
            got += n
        }
        return buf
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
