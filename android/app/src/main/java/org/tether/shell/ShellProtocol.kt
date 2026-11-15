// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import org.tether.proto.v1.ShellEnvelope
import java.io.DataInputStream
import java.io.EOFException
import java.io.IOException
import java.io.InputStream

/**
 * Wire format of proto/tether/v1/shell.proto. Pure JVM code (unit tested).
 *
 * - Control connection, and the first frame of every connection: u32 big-endian
 *   length + ShellEnvelope, at most 1 MiB.
 * - Mirror connection after ShellConnect: u8 kind, u32 big-endian length, payload.
 */
object ShellProtocol {
    const val VERSION = 1
    const val MAX_FRAME = 1 shl 20

    const val KIND_META = 1
    const val KIND_VIDEO = 2
    const val KIND_INPUT = 3

    const val FLAG_CONFIG = 1
    const val FLAG_KEY_FRAME = 2

    /** kind + length. */
    const val RECORD_HEADER = 5

    /** u64 presentation time + u8 flags in front of the Annex-B data of a video record. */
    const val VIDEO_HEADER = 9

    /** Largest record accepted from the desktop (InputEvent; paste text is the big one). */
    const val MAX_INPUT_RECORD = 1 shl 20

    class Record(val kind: Int, val payload: ByteArray)

    fun encodeFrame(envelope: ShellEnvelope): ByteArray {
        val body = ShellEnvelope.ADAPTER.encode(envelope)
        if (body.size > MAX_FRAME) throw IOException("frame too large: ${body.size}")
        val out = ByteArray(4 + body.size)
        putU32(out, 0, body.size)
        System.arraycopy(body, 0, out, 4, body.size)
        return out
    }

    /** Blocks for one frame. [EOFException] on a clean close, [IOException] on a bad length or body. */
    fun readFrame(input: InputStream): ShellEnvelope {
        val din = DataInputStream(input)
        val len = din.readInt()
        if (len < 0 || len > MAX_FRAME) throw IOException("bad frame length $len")
        val body = ByteArray(len)
        din.readFully(body)
        return ShellEnvelope.ADAPTER.decode(body)
    }

    /** A whole record (header + payload) for small payloads such as MirrorMeta. */
    fun encodeRecord(kind: Int, payload: ByteArray): ByteArray {
        val out = ByteArray(RECORD_HEADER + payload.size)
        out[0] = kind.toByte()
        putU32(out, 1, payload.size)
        System.arraycopy(payload, 0, out, RECORD_HEADER, payload.size)
        return out
    }

    /**
     * Writes the 14 bytes that precede the Annex-B data of a video record into
     * [out] at [offset]: kind 2, record length (9 + dataLength), PTS, flags.
     */
    fun putVideoHeader(out: ByteArray, offset: Int, ptsUs: Long, flags: Int, dataLength: Int) {
        out[offset] = KIND_VIDEO.toByte()
        putU32(out, offset + 1, VIDEO_HEADER + dataLength)
        for (i in 0 until 8) out[offset + 5 + i] = (ptsUs ushr (56 - 8 * i)).toByte()
        out[offset + 13] = flags.toByte()
    }

    /** Same header for an audio record (kind 2 on an AUDIO connection): PTS, flags, then one Opus packet. */
    fun putAudioHeader(out: ByteArray, offset: Int, ptsUs: Long, flags: Int, dataLength: Int) =
        putVideoHeader(out, offset, ptsUs, flags, dataLength)

    /** Blocks for one record; rejects payloads above [maxLength]. */
    fun readRecord(input: InputStream, maxLength: Int = MAX_INPUT_RECORD): Record {
        val din = DataInputStream(input)
        val kind = din.readUnsignedByte()
        val len = din.readInt()
        if (len < 0 || len > maxLength) throw IOException("bad record length $len")
        val payload = ByteArray(len)
        din.readFully(payload)
        return Record(kind, payload)
    }

    private fun putU32(out: ByteArray, offset: Int, value: Int) {
        out[offset] = (value ushr 24).toByte()
        out[offset + 1] = (value ushr 16).toByte()
        out[offset + 2] = (value ushr 8).toByte()
        out[offset + 3] = value.toByte()
    }
}
