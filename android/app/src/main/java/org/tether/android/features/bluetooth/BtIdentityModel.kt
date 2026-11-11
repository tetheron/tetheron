// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.bluetooth

import org.tether.proto.v1.BtIdentity

/** What the phone's adapter looks like right now; built from BluetoothAdapter/BluetoothHeadset. */
data class AdapterSnapshot(
    val present: Boolean,
    val enabled: Boolean,
    val name: String,
    /** Upper-case MACs of bonded devices. */
    val bonded: Set<String>,
    /** Upper-case MACs with a connected HFP (headset profile) link. */
    val hfpConnected: Set<String>,
) {
    companion object {
        val NONE = AdapterSnapshot(present = false, enabled = false, name = "", bonded = emptySet(), hfpConnected = emptySet())
    }
}

/** The desktop's side, from its BtIdentity. */
data class PeerBt(val mac: String, val name: String, val enabled: Boolean, val bonded: Boolean)

object BtIdentityModel {
    private val MAC = Regex("[0-9A-F]{2}(:[0-9A-F]{2}){5}")

    fun normalizeMac(mac: String): String? = mac.trim().uppercase().takeIf { MAC.matches(it) && it != "00:00:00:00:00:00" && it != "02:00:00:00:00:00" }

    /**
     * Phone → desktop identity for one peer. `mac` is always "": Android hands apps
     * 02:00:00:00:00:00 instead of the real address, so the desktop matches by name.
     */
    fun identity(adapter: AdapterSnapshot, peerMac: String?): BtIdentity {
        val mac = peerMac?.let { normalizeMac(it) }
        val bonded = adapter.present && mac != null && mac in adapter.bonded
        return BtIdentity(
            mac = "",
            name = if (adapter.present) adapter.name else "",
            enabled = adapter.present && adapter.enabled,
            bonded_to_peer = bonded,
            hfp_connected = bonded && adapter.enabled && mac in adapter.hfpConnected,
        )
    }
}

/** Remembers the last identity sent to each peer so only changes are pushed. */
class BtIdentityDiffer {
    private val last = HashMap<String, BtIdentity>()

    /** True (and remembered) if [identity] differs from what [peerId] last got. */
    @Synchronized
    fun offer(peerId: String, identity: BtIdentity): Boolean {
        if (last[peerId] == identity) return false
        last[peerId] = identity
        return true
    }

    @Synchronized
    fun forget(peerId: String) {
        last.remove(peerId)
    }
}
