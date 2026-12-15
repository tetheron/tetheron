// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.pairing

import org.tether.android.core.isDeviceId
import java.net.URLDecoder
import java.util.Base64

/** A `host:port` pair from the QR's `a=` entries. */
data class HostPort(val host: String, val port: Int) {
    override fun toString(): String = if (host.contains(':')) "[$host]:$port" else "$host:$port"

    companion object {
        /** Parses `host`, `host:port`, `[v6]:port` or bare `v6`. Default port 7360. */
        fun parse(text: String, defaultPort: Int = 7360): HostPort? {
            val s = text.trim()
            if (s.isEmpty()) return null
            if (s.startsWith("[")) {
                val end = s.indexOf(']')
                if (end < 0) return null
                val host = s.substring(1, end)
                val rest = s.substring(end + 1)
                val port = if (rest.startsWith(":")) rest.drop(1).toIntOrNull() ?: return null else defaultPort
                return HostPort(host, port).takeIf { port in 1..65535 }
            }
            val colons = s.count { it == ':' }
            return when {
                colons == 0 -> HostPort(s, defaultPort)
                colons == 1 -> {
                    val (h, p) = s.split(':')
                    val port = p.toIntOrNull() ?: return null
                    if (h.isBlank() || port !in 1..65535) null else HostPort(h, port)
                }
                else -> HostPort(s, defaultPort) // bare IPv6 literal
            }
        }
    }
}

/**
 * Parsed `tether://pair?v=1&id=<device_id>&n=<name>&a=<ip:port>&a=…&s=<base64url secret>`.
 */
data class QrPairing(
    val version: Int,
    val deviceId: String,
    val name: String,
    val addresses: List<HostPort>,
    val secret: ByteArray,
) {
    override fun equals(other: Any?): Boolean =
        other is QrPairing && other.version == version && other.deviceId == deviceId &&
            other.name == name && other.addresses == addresses && other.secret.contentEquals(secret)

    override fun hashCode(): Int = deviceId.hashCode() * 31 + secret.contentHashCode()

    companion object {
        const val SCHEME = "tether"
        const val HOST = "pair"

        /** Returns null if [text] is not a valid Tether pairing URI. */
        fun parse(text: String): QrPairing? {
            val s = text.trim()
            val prefix = "$SCHEME://$HOST"
            if (!s.startsWith(prefix, ignoreCase = true)) return null
            val afterHost = s.substring(prefix.length)
            val query = when {
                afterHost.isEmpty() -> ""
                afterHost.startsWith("?") -> afterHost.substring(1)
                afterHost.startsWith("/?") -> afterHost.substring(2)
                else -> return null
            }
            val params = LinkedHashMap<String, MutableList<String>>()
            for (pair in query.split('&')) {
                if (pair.isEmpty()) continue
                val eq = pair.indexOf('=')
                val k = if (eq < 0) pair else pair.substring(0, eq)
                val v = if (eq < 0) "" else pair.substring(eq + 1)
                params.getOrPut(decode(k)) { mutableListOf() }.add(decode(v))
            }
            val version = params["v"]?.firstOrNull()?.toIntOrNull() ?: return null
            if (version != 1) return null
            val id = params["id"]?.firstOrNull()?.lowercase() ?: return null
            if (!id.isDeviceId()) return null
            val name = org.tether.android.transport.Protocol.cleanName(params["n"]?.firstOrNull())
            val addresses = params["a"].orEmpty().mapNotNull { HostPort.parse(it) }
            val secretB64 = params["s"]?.firstOrNull() ?: return null
            val secret = try {
                Base64.getUrlDecoder().decode(secretB64.trimEnd('='))
            } catch (_: IllegalArgumentException) {
                return null
            }
            if (secret.isEmpty()) return null
            return QrPairing(version, id, name, addresses, secret)
        }

        private fun decode(s: String): String = try {
            URLDecoder.decode(s.replace("+", "%2B"), "UTF-8")
        } catch (_: IllegalArgumentException) {
            s
        }
    }
}
