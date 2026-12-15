// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import android.content.Context
import org.tether.android.core.Permissions
import org.tether.android.core.Settings
import org.tether.proto.v1.DeviceKind
import org.tether.proto.v1.Envelope

/** Constants from docs/reference/protocol.md shared across the transport. */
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

    /** Announced by a device that does code pairing with commit/reveal (ADR-0020). */
    const val CAP_PAIR_COMMIT = "pair.commit"

    // Limits before pairing (docs/reference/protocol.md "Limits before pairing", ADR-0020).
    /** Frame limit once the peer's certificate is trusted. */
    const val MAX_FRAME_TRUSTED = 4 * 1024 * 1024
    /** Frame limit while the peer's certificate is not trusted. */
    const val MAX_FRAME_UNTRUSTED = 64 * 1024
    /** Whole TLS handshake of an accepted connection (not per read). */
    const val HANDSHAKE_TIMEOUT_MS = 10_000L
    /** First frame of an accepted connection, counted from the end of the handshake. */
    const val FIRST_FRAME_TIMEOUT_MS = 10_000L
    /** Accepted connections still in the TLS handshake or waiting for their first frame. */
    const val MAX_PENDING_CONNECTIONS = 32
    const val MAX_PENDING_PER_ADDRESS = 4
    /** Accepted sessions past Hello whose peer is not trusted. */
    const val MAX_UNPAIRED_SESSIONS = 8
    const val MAX_UNPAIRED_PER_ADDRESS = 2
    const val PAIR_REQUESTS_PER_WINDOW = 5
    const val PAIR_REQUEST_WINDOW_MS = 60_000L
    /** Waiting time after a rejected / timed out / mismatching request: doubles from min to max. */
    const val PAIR_COOLDOWN_MIN_MS = 30_000L
    const val PAIR_COOLDOWN_MAX_MS = 600_000L
    /** A remote address or device id with no request for this long starts from zero again. */
    const val PAIR_COOLDOWN_FORGET_MS = 3_600_000L
    /** How long a responder waits for `PairReveal` after its `PairResponse` (nothing is on screen yet). */
    const val PAIR_REVEAL_TIMEOUT_MS = 10_000L

    // Secondary streams (docs/reference/protocol.md "Secondary streams", ADR-0014).
    const val STREAM_ORPHAN_HOLD_MS = 10_000L
    const val STREAMS_PER_PEER = 4
    const val PROGRESS_INTERVAL_MS = 500L
    const val CANCEL_WHOLE_TRANSFER = 0xFFFFFFFFL
    const val OFFER_TIMEOUT_MS = 60_000L
    const val CLIPBOARD_MAX_BYTES = 1024 * 1024

    /** Capabilities every build announces regardless of permissions (M1 set). */
    val BASE_CAPABILITIES: List<String> = listOf(
        CAP_PAIR_COMMIT, "battery", "deviceinfo", "notifications", "notifications.reply", "blobs",
    )

    /**
     * Capabilities announced in `Hello`, computed per connection (docs/reference/protocol.md
     * "Capabilities": a capability is advertised only while the permission behind it is
     * held and the user has the feature switched on).
     */
    fun capabilities(context: Context, settings: Settings?): List<String> = buildList {
        addAll(BASE_CAPABILITIES)
        add("disconnect")
        add("streams")
        if (settings?.syncMessages != false && Permissions.messages(context)) {
            add("messages")
            add("messages.mms")
        }
        if (settings?.syncContacts != false && Permissions.contacts(context)) add("contacts")
        if (settings?.syncMedia != false && Permissions.notificationListener(context)) add("media")
        add("volume")
        add("dnd")
        add("ring")
        if (Permissions.phoneState(context)) add("connectivity")
        if (settings?.clipboardEnabled != false) add("clipboard")
        add("files")
        if (settings?.syncPhotos != false && Permissions.photos(context)) add("photos")
        // Milestone 3 (docs/reference/protocol.md "Calls", ADR-0015).
        if (settings?.syncCalls != false && Permissions.calls(context)) {
            add("calls")
            if (Permissions.callPhone(context)) add("calls.dial")
        }
        if (settings?.syncCallLog != false && Permissions.callLog(context)) add("calllog")
        if (settings?.bluetoothEnabled != false && Permissions.bluetooth(context)) add("bluetooth")
        // Milestone 4 (docs/reference/protocol.md "Enhanced tier"): AdbLink, AdbWifiState, AdbWifiRequest.
        add("enhance")
        // Milestone 4.2: launchable apps for app streaming (icons travel as blobs).
        add("apps")
    }

    /** Throttles from docs/reference/protocol.md "Calls". */
    const val CALL_STATE_MIN_INTERVAL_MS = 200L
    const val CALL_LOG_PUSH_INTERVAL_MS = 2_000L
    const val CALL_LOG_MAX_PAGE = 500

    /** Longest peer-supplied device name that is kept (code points). */
    const val MAX_NAME_CHARS = 64

    /**
     * A name that came from the network (beacon, mDNS record, QR code, `Hello`) made safe to
     * show in a list or a notification: control characters, line breaks and the Unicode
     * direction overrides are dropped, runs of white space become one space, and the
     * result is cut to [MAX_NAME_CHARS] code points. May return "".
     */
    fun cleanName(raw: String?): String {
        if (raw.isNullOrEmpty()) return ""
        val out = StringBuilder()
        var count = 0
        var pendingSpace = false
        var i = 0
        // Never walk more than a bounded prefix of a hostile string.
        val end = minOf(raw.length, MAX_NAME_CHARS * 16)
        while (i < end && count < MAX_NAME_CHARS) {
            val cp = raw.codePointAt(i)
            i += Character.charCount(cp)
            val type = Character.getType(cp)
            when {
                Character.isWhitespace(cp) || Character.isSpaceChar(cp) -> pendingSpace = out.isNotEmpty()
                Character.isISOControl(cp) || type == Character.FORMAT.toInt() || type == Character.SURROGATE.toInt() ||
                    type == Character.PRIVATE_USE.toInt() || type == Character.UNASSIGNED.toInt() -> Unit
                else -> {
                    if (pendingSpace && count < MAX_NAME_CHARS - 1) {
                        out.append(' ')
                        count++
                    }
                    pendingSpace = false
                    out.appendCodePoint(cp)
                    count++
                }
            }
        }
        return out.toString()
    }

    private val REF_ID = Regex("[A-Za-z0-9._-]{1,64}")

    /** Peer-supplied request/transfer ids that end up in file names must be plain tokens. */
    fun isValidRefId(id: String): Boolean = REF_ID.matches(id)

    /** Messages an unpaired session may carry (docs/reference/protocol.md, verification rule 3). */
    fun isAllowedUnpaired(env: Envelope): Boolean =
        env.hello != null || env.ping != null || env.pong != null ||
            env.pair_request != null || env.pair_response != null ||
            env.pair_reveal != null || env.pair_confirm != null || env.pair_reject != null || env.unpair != null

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
    val capabilities: List<String> = Protocol.BASE_CAPABILITIES,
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
