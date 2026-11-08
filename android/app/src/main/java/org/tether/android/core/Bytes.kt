// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.core

import java.security.MessageDigest
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

private val HEX_CHARS = "0123456789abcdef".toCharArray()

/** Lowercase hex encoding. */
fun ByteArray.toHex(): String {
    val out = CharArray(size * 2)
    var i = 0
    for (b in this) {
        val v = b.toInt() and 0xff
        out[i++] = HEX_CHARS[v ushr 4]
        out[i++] = HEX_CHARS[v and 0x0f]
    }
    return String(out)
}

/** Decodes a hex string (either case). Throws [IllegalArgumentException] on malformed input. */
fun String.hexToBytes(): ByteArray {
    require(length % 2 == 0) { "odd-length hex string" }
    val out = ByteArray(length / 2)
    for (i in out.indices) {
        val hi = Character.digit(this[2 * i], 16)
        val lo = Character.digit(this[2 * i + 1], 16)
        require(hi >= 0 && lo >= 0) { "invalid hex character" }
        out[i] = ((hi shl 4) or lo).toByte()
    }
    return out
}

fun sha256(vararg parts: ByteArray): ByteArray {
    val md = MessageDigest.getInstance("SHA-256")
    for (p in parts) md.update(p)
    return md.digest()
}

fun hmacSha256(key: ByteArray, message: ByteArray): ByteArray {
    val mac = Mac.getInstance("HmacSHA256")
    mac.init(SecretKeySpec(key, "HmacSHA256"))
    return mac.doFinal(message)
}

/** True when the string is exactly 64 lowercase hex characters (a Tether device id). */
fun String.isDeviceId(): Boolean =
    length == 64 && all { it in '0'..'9' || it in 'a'..'f' }
