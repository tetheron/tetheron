// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

import android.os.OutcomeReceiver
import android.telecom.Call
import android.telecom.CallEndpoint
import android.telecom.CallEndpointException
import android.telecom.InCallService
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.tether.android.core.TLog
import java.util.concurrent.Executor

/**
 * Call-companion InCallService (ADR-0015). Telecom binds it only when this app is enabled
 * as a call companion: the app holds `CALL_COMPANION_APP` and is listed in Telecom's
 * companion apps (on One UI 8.5 the `CALL_COMPANION` role does not exist; the only way in is
 * `adb shell telecom add-or-remove-call-companion-app org.tether.android 1`, which lasts until
 * Telecom restarts). When bound, its Call objects drive [CallsFeature]: exact per-call
 * state, numbers, answer/reject/disconnect, mute and audio routing. Otherwise CallsFeature
 * falls back to TelephonyCallback + TelecomManager.
 *
 * Callbacks arrive on the main thread and only update [CompanionCalls]; no I/O here.
 */
class TetherInCallService : InCallService() {
    private val callbacks = HashMap<Call, Call.Callback>()

    override fun onCreate() {
        super.onCreate()
        TLog.i(TAG, "companion InCallService bound by Telecom")
        CompanionCalls.attach(this)
    }

    override fun onDestroy() {
        callbacks.forEach { (call, cb) -> runCatching { call.unregisterCallback(cb) } }
        callbacks.clear()
        CompanionCalls.detach(this)
        TLog.i(TAG, "companion InCallService unbound")
        super.onDestroy()
    }

    override fun onCallAdded(call: Call) {
        val cb = object : Call.Callback() {
            override fun onStateChanged(call: Call, state: Int) = CompanionCalls.changed()
            override fun onDetailsChanged(call: Call, details: Call.Details) = CompanionCalls.changed()
            override fun onParentChanged(call: Call, parent: Call?) = CompanionCalls.changed()
            override fun onCallDestroyed(call: Call) = CompanionCalls.changed()
        }
        call.registerCallback(cb)
        callbacks[call] = cb
        CompanionCalls.changed()
    }

    override fun onCallRemoved(call: Call) {
        callbacks.remove(call)?.let { runCatching { call.unregisterCallback(it) } }
        CompanionCalls.changed()
    }

    override fun onMuteStateChanged(isMuted: Boolean) {
        CompanionCalls.muted = isMuted
        CompanionCalls.changed()
    }

    override fun onCallEndpointChanged(callEndpoint: CallEndpoint) {
        CompanionCalls.endpoint = callEndpoint
        CompanionCalls.changed()
    }

    override fun onAvailableCallEndpointsChanged(availableEndpoints: List<CallEndpoint>) {
        CompanionCalls.endpoints = availableEndpoints.toList()
        CompanionCalls.changed()
    }

    private companion object {
        const val TAG = "Calls"
    }
}

/** Process-wide view of the companion InCallService, read by [CallsFeature]. */
object CompanionCalls {
    @Volatile private var service: TetherInCallService? = null
    @Volatile var muted: Boolean = false
    @Volatile var endpoint: CallEndpoint? = null
    @Volatile var endpoints: List<CallEndpoint> = emptyList()

    private val _version = MutableStateFlow(0L)

    /** Bumped on every change; CallsFeature collects it to schedule a push. */
    val version: StateFlow<Long> = _version.asStateFlow()

    val bound: Boolean get() = service != null

    internal fun attach(s: TetherInCallService) {
        service = s
        changed()
    }

    internal fun detach(s: TetherInCallService) {
        if (service === s) {
            service = null
            endpoint = null
            endpoints = emptyList()
        }
        changed()
    }

    internal fun changed() {
        _version.value = _version.value + 1
    }

    /** Top-level calls (conference children are folded into their parent). */
    fun calls(): List<Call> = service?.calls.orEmpty().filter { it.parent == null }

    fun setMuted(on: Boolean): Boolean {
        val s = service ?: return false
        s.setMuted(on)
        return true
    }

    /** Asks Telecom to switch the call audio endpoint; [done] gets null on success or an error text. */
    fun requestEndpoint(target: CallEndpoint, executor: Executor, done: (String?) -> Unit): Boolean {
        val s = service ?: return false
        s.requestCallEndpointChange(
            target, executor,
            object : OutcomeReceiver<Void, CallEndpointException> {
                override fun onResult(result: Void?) = done(null)
                override fun onError(error: CallEndpointException) = done("route_failed: ${error.message}")
            },
        )
        return true
    }
}
