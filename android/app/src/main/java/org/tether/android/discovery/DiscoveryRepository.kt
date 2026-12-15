// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.discovery

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.tether.proto.v1.DeviceKind
import java.net.InetSocketAddress

/**
 * Unified view over mDNS, UDP beacons and manual entries. Entries expire 90 s after
 * they were last seen unless they came from a manual entry.
 */
class DiscoveryRepository(scope: CoroutineScope) {
    private val _desktops = MutableStateFlow<Map<String, DiscoveredDesktop>>(emptyMap())
    val desktops: StateFlow<List<DiscoveredDesktop>> = _desktops
        .map { map -> map.values.sortedByDescending { it.lastSeenMs } }
        .stateIn(scope, SharingStarted.Eagerly, emptyList())

    init {
        scope.launch {
            while (isActive) {
                delay(15_000)
                val cutoff = System.currentTimeMillis() - EXPIRY_MS
                _desktops.update { map ->
                    map.filterValues { it.lastSeenMs >= cutoff || DiscoverySource.MANUAL in it.sources }
                }
            }
        }
    }

    fun report(
        id: String,
        name: String,
        kind: DeviceKind,
        addresses: List<InetSocketAddress>,
        source: DiscoverySource,
    ) {
        if (id.isEmpty() && addresses.isEmpty()) return
        // Beacons and mDNS records come from anyone on the network.
        @Suppress("NAME_SHADOWING")
        val name = org.tether.android.transport.Protocol.cleanName(name)
        val now = System.currentTimeMillis()
        _desktops.update { map ->
            val key = if (id.isNotEmpty()) id else "manual:${addresses.first()}"
            val prev = map[key]
            val merged = if (prev == null) {
                DiscoveredDesktop(id, name, kind, addresses.distinct(), setOf(source), now)
            } else {
                prev.copy(
                    name = name.ifBlank { prev.name },
                    kind = if (kind != DeviceKind.DEVICE_KIND_UNSPECIFIED) kind else prev.kind,
                    addresses = (addresses + prev.addresses).distinct().take(8),
                    sources = prev.sources + source,
                    lastSeenMs = now,
                )
            }
            map + (key to merged)
        }
    }

    /** User-entered `host[:port]`. Identity is learned on connect. */
    fun addManual(address: InetSocketAddress) {
        report("", address.hostString, DeviceKind.DEVICE_KIND_UNSPECIFIED, listOf(address), DiscoverySource.MANUAL)
    }

    fun removeManual(key: String) {
        _desktops.update { it - key }
    }

    /** Drops stale mDNS/beacon entries (e.g. after a network change). Manual entries stay. */
    fun clearVolatile() {
        _desktops.update { map -> map.filterValues { DiscoverySource.MANUAL in it.sources } }
    }

    /** Current address hints for a known device id, freshest first. */
    fun addressesFor(id: String): List<InetSocketAddress> = _desktops.value[id]?.addresses.orEmpty()

    private companion object {
        const val EXPIRY_MS = 90_000L
    }
}
