// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import org.tether.proto.v1.DeviceKind
import org.tether.proto.v1.Envelope

/** Constants from docs/protocol.md shared across the transport. */
object Protocol {
    const val PORT = 7360
    const val VERSION = 1
    const val ALPN = "tether/1"
    const val SERVICE_TYPE = "_tether._tcp"
    const val CONNECT_TIMEOUT_MS = 5_000
    const val HELLO_TIMEOUT_MS = 10_000
    const val PING_IDLE_MS = 15_000L
    const val DEAD_AFTER_MS = 45_000
    const val PAIRING_TIMEOUT_MS = 60_000L
    const val BEACON_INTERVAL_MS = 5_000L
    const val RECONNECT_MIN_MS = 1_000L
    const val RECONNECT_MAX_MS = 60_000L

    /** Capabilities this app announces in Hello (M1). */
    val CAPABILITIES: List<String> = listOf(
        "battery", "deviceinfo", "notifications", "notifications.reply", "blobs",
    )

    /** Messages an unpaired session may carry (docs/protocol.md, verification rule 3). */
    fun isAllowedUnpaired(env: Envelope): Boolean =
        env.hello != null || env.ping != null || env.pong != null ||
            env.pair_request != null || env.pair_response != null ||
            env.pair_confirm != null || env.pair_reject != null || env.unpair != null

    fun kindLabel(kind: DeviceKind): String = when (kind) {
        DeviceKind.DEVICE_KIND_DESKTOP -> "desktop"
        DeviceKind.DEVICE_KIND_PHONE -> "phone"
        DeviceKind.DEVICE_KIND_TABLET -> "tablet"
        DeviceKind.DEVICE_KIND_UNSPECIFIED -> "unknown"
    }

    fun kindFromLabel(label: String?): DeviceKind = when (label) {
        "desktop" -> DeviceKind.DEVICE_KIND_DESKTOP
        "phone" -> DeviceKind.DEVICE_KIND_PHONE
        "tablet" -> DeviceKind.DEVICE_KIND_TABLET
        else -> DeviceKind.DEVICE_KIND_UNSPECIFIED
    }
}

/** What we announce about ourselves. */
data class LocalInfo(
    val deviceId: String,
    val name: String,
    val appVersion: String,
    val kind: DeviceKind = DeviceKind.DEVICE_KIND_PHONE,
    val capabilities: List<String> = Protocol.CAPABILITIES,
)

/** What the peer announced in its Hello. */
data class PeerInfo(
    val deviceId: String,
    val name: String,
    val kind: DeviceKind,
    val capabilities: Set<String>,
    val appVersion: String,
) {
    fun has(capability: String) = capability in capabilities
}
