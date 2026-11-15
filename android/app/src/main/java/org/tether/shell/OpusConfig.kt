// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

/**
 * Android's Opus encoder does not emit a bare identification header as codec config.
 * Its config buffer is a sequence of blocks: the marker `AOPUSHDR`, a 64-bit length in
 * native byte order (little-endian on every Android ABI), the `OpusHead` bytes, then
 * `AOPUSDLY` / `AOPUSPRL` blocks. The stream wants `OpusHead` alone. Pure JVM code.
 */
object OpusConfig {
    private val MARKER = "AOPUSHDR".toByteArray(Charsets.US_ASCII)
    private val HEAD = "OpusHead".toByteArray(Charsets.US_ASCII)

    /** The `OpusHead` header inside [config], or null when the buffer is something else. */
    fun extractHead(config: ByteArray, offset: Int = 0, length: Int = config.size - offset): ByteArray? {
        if (startsWith(config, offset, length, HEAD)) return config.copyOfRange(offset, offset + length)
        if (!startsWith(config, offset, length, MARKER) || length < 16) return null
        var size = 0L
        for (i in 7 downTo 0) size = (size shl 8) or (config[offset + 8 + i].toLong() and 0xff)
        if (size < HEAD.size || size > length - 16) return null
        val start = offset + 16
        if (!startsWith(config, start, size.toInt(), HEAD)) return null
        return config.copyOfRange(start, start + size.toInt())
    }

    private fun startsWith(data: ByteArray, offset: Int, length: Int, prefix: ByteArray): Boolean {
        if (length < prefix.size || offset < 0 || offset + prefix.size > data.size) return false
        for (i in prefix.indices) if (data[offset + i] != prefix[i]) return false
        return true
    }
}
