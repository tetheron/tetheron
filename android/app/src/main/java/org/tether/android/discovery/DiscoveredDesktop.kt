// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.discovery

import org.tether.proto.v1.DeviceKind
import java.net.InetSocketAddress

enum class DiscoverySource { MDNS, BEACON, MANUAL, QR }

/** A desktop seen on the network, merged across sources by device id. */
data class DiscoveredDesktop(
    /** Device id, or empty for a manual address whose identity is unknown until Hello. */
    val id: String,
    val name: String,
    val kind: DeviceKind,
    val addresses: List<InetSocketAddress>,
    val sources: Set<DiscoverySource>,
    val lastSeenMs: Long,
) {
    /** Stable key for lists: the id when known, else the first address. */
    val key: String get() = id.ifEmpty { "manual:${addresses.firstOrNull()}" }
}
