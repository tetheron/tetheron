// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.tether.proto.v1.AudioRoute
import org.tether.proto.v1.Call
import org.tether.proto.v1.CallDirection
import org.tether.proto.v1.CallStatus

/*
 * Platform-free pieces of the calls feature, unit-tested in CallModelTest. Telecom and
 * Telephony constants are compile-time ints, so mapping them here needs no Android runtime.
 */

/** One call as a source (companion InCallService or the Telephony fallback) sees it. */
data class RawCall(
    /** Source identity: the `android.telecom.Call` object, or a fallback string key. */
    val key: Any,
    val number: String,
    val status: CallStatus,
    val direction: CallDirection,
    val startMs: Long,
    val connectedMs: Long,
    val subId: Int,
)

object CallMapping {
    // android.telecom.Call.STATE_* (stable public API values).
    private const val STATE_NEW = 0
    private const val STATE_DIALING = 1
    private const val STATE_RINGING = 2
    private const val STATE_HOLDING = 3
    private const val STATE_ACTIVE = 4
    private const val STATE_DISCONNECTED = 7
    private const val STATE_SELECT_PHONE_ACCOUNT = 8
    private const val STATE_CONNECTING = 9
    private const val STATE_DISCONNECTING = 10
    private const val STATE_PULLING_CALL = 11
    private const val STATE_AUDIO_PROCESSING = 12
    private const val STATE_SIMULATED_RINGING = 13

    /** Telecom call state → wire status; null = not shown (call screening's audio processing). */
    fun status(telecomState: Int): CallStatus? = when (telecomState) {
        STATE_RINGING, STATE_SIMULATED_RINGING -> CallStatus.CALL_STATUS_RINGING
        STATE_NEW, STATE_DIALING, STATE_CONNECTING, STATE_SELECT_PHONE_ACCOUNT, STATE_PULLING_CALL -> CallStatus.CALL_STATUS_DIALING
        STATE_ACTIVE -> CallStatus.CALL_STATUS_ACTIVE
        STATE_HOLDING -> CallStatus.CALL_STATUS_HOLDING
        STATE_DISCONNECTED, STATE_DISCONNECTING -> CallStatus.CALL_STATUS_ENDED
        STATE_AUDIO_PROCESSING -> null
        else -> null
    }

    /** android.telecom.Call.Details.DIRECTION_* → wire direction. */
    fun direction(telecomDirection: Int): CallDirection = when (telecomDirection) {
        0 -> CallDirection.CALL_DIRECTION_INCOMING
        1 -> CallDirection.CALL_DIRECTION_OUTGOING
        else -> CallDirection.CALL_DIRECTION_UNSPECIFIED
    }

    /** android.telecom.CallEndpoint.TYPE_* → wire route. */
    fun routeForEndpoint(endpointType: Int): AudioRoute = when (endpointType) {
        1, 3 -> AudioRoute.AUDIO_ROUTE_PHONE // earpiece, wired headset
        2 -> AudioRoute.AUDIO_ROUTE_BLUETOOTH
        4 -> AudioRoute.AUDIO_ROUTE_SPEAKER
        else -> AudioRoute.AUDIO_ROUTE_UNSPECIFIED // streaming / unknown
    }

    /** Wire route → android.telecom.CallEndpoint.TYPE_* candidates, in preference order. */
    fun endpointTypesFor(route: AudioRoute): List<Int> = when (route) {
        AudioRoute.AUDIO_ROUTE_PHONE -> listOf(1, 3)
        AudioRoute.AUDIO_ROUTE_SPEAKER -> listOf(4)
        AudioRoute.AUDIO_ROUTE_BLUETOOTH -> listOf(2)
        AudioRoute.AUDIO_ROUTE_UNSPECIFIED -> emptyList()
    }

    /** android.media.AudioDeviceInfo.TYPE_* of the communication device → wire route. */
    fun routeForAudioDevice(deviceType: Int): AudioRoute = when (deviceType) {
        1, 3, 4, 11, 22 -> AudioRoute.AUDIO_ROUTE_PHONE // earpiece, wired headset/headphones, USB device/headset
        2 -> AudioRoute.AUDIO_ROUTE_SPEAKER
        7, 26, 27, 30 -> AudioRoute.AUDIO_ROUTE_BLUETOOTH // SCO, BLE headset/speaker/broadcast
        else -> AudioRoute.AUDIO_ROUTE_UNSPECIFIED
    }

    private val DIALABLE = Regex("[0-9+*#,;() .\\-]{1,64}")

    /** Numbers accepted for `CallCommand{DIAL}`: digits and dial-string punctuation only. */
    fun isDialable(number: String): Boolean = DIALABLE.matches(number) && number.any { it.isDigit() }
}

/**
 * Assigns stable ids to calls across source updates and emits each ended call exactly once
 * (docs/reference/protocol.md "Call state": an ENDED call appears once, then vanishes).
 *
 * Usage per push: [update] with the source's current calls, read [snapshot], send it, then
 * [commit] so the ENDED entries that were just sent are dropped. Thread-safe; the push path
 * serialises update/snapshot/commit, commands only read.
 */
class CallTracker(private val newId: () -> String) {
    class Entry(val id: String, val raw: RawCall)

    private val live = LinkedHashMap<Any, Entry>()
    private val pendingEnded = LinkedHashMap<Any, Entry>()
    /** Keys whose ENDED was already emitted while the source still lists them (DISCONNECTED Telecom calls linger). */
    private val endedEmitted = HashSet<Any>()

    @Synchronized
    fun update(raws: List<RawCall>) {
        val seen = HashSet<Any>()
        for (r in raws) {
            seen += r.key
            if (r.key in endedEmitted) continue
            val id = live[r.key]?.id ?: pendingEnded[r.key]?.id ?: newId()
            if (r.status == CallStatus.CALL_STATUS_ENDED) {
                live.remove(r.key)
                pendingEnded[r.key] = Entry(id, r)
            } else {
                live[r.key] = Entry(id, r)
            }
        }
        val gone = live.keys.filter { it !in seen }
        for (k in gone) {
            val e = live.remove(k) ?: continue
            pendingEnded[k] = Entry(e.id, e.raw.copy(status = CallStatus.CALL_STATUS_ENDED))
        }
        endedEmitted.retainAll(seen)
    }

    /** Live calls plus calls that ended since the last [commit], oldest first. */
    @Synchronized
    fun snapshot(): List<Entry> = (live.values + pendingEnded.values).sortedWith(compareBy({ it.raw.startMs }, { it.id }))

    @Synchronized
    fun commit() {
        endedEmitted.addAll(pendingEnded.keys)
        pendingEnded.clear()
    }

    val hasLiveCalls: Boolean @Synchronized get() = live.isNotEmpty()

    @Synchronized
    fun idFor(key: Any): String? = live[key]?.id

    /** Source key of the live call with wire id [id]. */
    @Synchronized
    fun keyFor(id: String): Any? = live.entries.firstOrNull { it.value.id == id }?.key

    @Synchronized
    fun liveEntries(): List<Entry> = live.values.toList()
}

/** Dedupe rule for pushes: identical states are not re-sent, nor an empty list right after the ENDED frame. */
object CallStatePolicy {
    fun shouldSend(last: List<Call>?, next: List<Call>, lastFlags: Pair<Boolean, Boolean>?, nextFlags: Pair<Boolean, Boolean>): Boolean {
        if (last == null) return next.isNotEmpty()
        if (last == next && lastFlags == nextFlags) return false
        if (next.isEmpty() && last.all { it.status == CallStatus.CALL_STATUS_ENDED }) return false
        return true
    }
}

/**
 * Fallback call model for one subscription, driven by `TelephonyCallback.CallStateListener`
 * (aggregate IDLE / RINGING / OFFHOOK) plus numbers from `ACTION_PHONE_STATE_CHANGED`.
 *
 * Limits (documented in docs/reference/protocol.md): an outgoing call is reported ACTIVE from OFFHOOK
 * because the radio's "answered" moment is not visible to normal apps; a waiting call that
 * leaves RINGING while another call is up is assumed answered (the other one is put on HOLD).
 */
class TelephonyCallModel(private val subId: Int, private val newKey: () -> String) {
    private var state = IDLE
    private var initialised = false
    private val calls = ArrayList<RawCall>()
    private var hint: Pair<Int, String>? = null
    private var hintAt = 0L

    /** A number the app itself is about to dial (CallCommand DIAL), used for the next IDLE → OFFHOOK. */
    var pendingDial: String? = null
    private var pendingDialAt = 0L

    fun notePendingDial(number: String, now: Long) {
        pendingDial = number
        pendingDialAt = now
    }

    fun onState(newState: Int, now: Long) {
        val first = !initialised
        initialised = true
        val old = state
        state = newState
        if (old == newState && !first) return
        when (newState) {
            IDLE -> calls.clear()
            RINGING -> if (calls.none { it.status == CallStatus.CALL_STATUS_RINGING }) {
                calls += RawCall(newKey(), hintFor(RINGING, now), CallStatus.CALL_STATUS_RINGING, CallDirection.CALL_DIRECTION_INCOMING, now, 0, subId)
            }
            OFFHOOK -> {
                val ringing = calls.indexOfFirst { it.status == CallStatus.CALL_STATUS_RINGING }
                if (ringing >= 0) {
                    for (i in calls.indices) {
                        if (i != ringing && calls[i].status == CallStatus.CALL_STATUS_ACTIVE) calls[i] = calls[i].copy(status = CallStatus.CALL_STATUS_HOLDING)
                    }
                    calls[ringing] = calls[ringing].copy(status = CallStatus.CALL_STATUS_ACTIVE, connectedMs = now)
                } else if (calls.isEmpty()) {
                    val dial = pendingDial?.takeIf { now - pendingDialAt < PENDING_DIAL_MS }
                    pendingDial = null
                    val number = dial ?: hintFor(OFFHOOK, now)
                    val direction = when {
                        dial != null -> CallDirection.CALL_DIRECTION_OUTGOING
                        first -> CallDirection.CALL_DIRECTION_UNSPECIFIED // already in a call when we started watching
                        else -> CallDirection.CALL_DIRECTION_OUTGOING
                    }
                    calls += RawCall(newKey(), number, CallStatus.CALL_STATUS_ACTIVE, direction, now, now, subId)
                }
            }
        }
    }

    /** A number from the PHONE_STATE broadcast; it may arrive before or after the matching callback. */
    fun onNumber(broadcastState: Int, number: String, now: Long) {
        if (number.isBlank()) return
        val target = when (broadcastState) {
            RINGING -> calls.indexOfLast { it.status == CallStatus.CALL_STATUS_RINGING && it.number.isEmpty() }
            OFFHOOK -> calls.indexOfLast { it.number.isEmpty() && it.direction != CallDirection.CALL_DIRECTION_INCOMING }
            else -> -1
        }
        if (target >= 0) {
            calls[target] = calls[target].copy(number = number)
        } else {
            hint = broadcastState to number
            hintAt = now
        }
    }

    fun calls(): List<RawCall> = calls.toList()

    private fun hintFor(forState: Int, now: Long): String {
        val h = hint ?: return ""
        hint = null
        return if (h.first == forState && now - hintAt < HINT_MS) h.second else ""
    }

    companion object {
        // TelephonyManager.CALL_STATE_*
        const val IDLE = 0
        const val RINGING = 1
        const val OFFHOOK = 2
        private const val HINT_MS = 3_000L
        private const val PENDING_DIAL_MS = 15_000L
    }
}

/**
 * Coalescing throttle: [request] runs [action] as soon as possible but never more often than
 * once per [intervalMs]; requests made while a run is pending or in progress collapse into one
 * follow-up run.
 */
class PushThrottle(
    private val scope: CoroutineScope,
    private val intervalMs: Long,
    private val clock: () -> Long,
    private val onError: (Throwable) -> Unit = {},
    private val action: suspend () -> Unit,
) {
    private val lock = Any()
    private var job: Job? = null
    private var dirty = false
    private var lastRun = Long.MIN_VALUE / 2

    fun request() {
        synchronized(lock) {
            dirty = true
            if (job?.isActive == true) return
            job = scope.launch { loop() }
        }
    }

    private suspend fun loop() {
        while (true) {
            val wait = synchronized(lock) { lastRun + intervalMs - clock() }
            if (wait > 0) delay(wait)
            synchronized(lock) {
                if (!dirty) {
                    job = null
                    return
                }
                dirty = false
                lastRun = clock()
            }
            try {
                action()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                onError(e)
            }
        }
    }
}
