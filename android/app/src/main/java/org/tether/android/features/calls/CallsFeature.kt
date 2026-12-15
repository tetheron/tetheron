// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

import android.Manifest
import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.net.Uri
import android.os.Bundle
import android.os.SystemClock
import android.telecom.TelecomManager
import android.telecom.VideoProfile
import android.telephony.SubscriptionManager
import android.telephony.TelephonyCallback
import android.telephony.TelephonyManager
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.tether.android.core.Permissions
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Protocol
import org.tether.android.transport.Session
import org.tether.proto.v1.AudioRoute
import org.tether.proto.v1.Call
import org.tether.proto.v1.CallAction
import org.tether.proto.v1.CallCommand
import org.tether.proto.v1.CallCommandResult
import org.tether.proto.v1.CallState
import org.tether.proto.v1.CallStatus
import org.tether.proto.v1.Envelope
import java.io.IOException
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import kotlin.coroutines.resume

/**
 * Calls (docs/reference/protocol.md "Calls", ADR-0015): pushes `CallState` (full list, ≤ 1 per 200 ms,
 * ENDED once) and executes `CallCommand`s, always answering `CallCommandResult`.
 *
 * Source of truth: the companion [TetherInCallService] when Telecom binds it, otherwise
 * per-SIM `TelephonyCallback.CallStateListener` (state) + `ACTION_PHONE_STATE_CHANGED`
 * (numbers, needs READ_CALL_LOG), with `TelecomManager` for commands.
 */
class CallsFeature(
    private val context: Context,
    private val lookup: CallerLookup,
    private val subIds: SubIds,
    private val settings: SettingsRepository,
    private val scope: CoroutineScope,
    /** Bluetooth name the desktop announced in its BtIdentity, for ROUTE=BLUETOOTH. */
    private val peerBtName: (peerId: String) -> String?,
) : Feature {
    private var engine: EngineContext? = null
    private val telecom = context.getSystemService(TelecomManager::class.java)
    private val telephony = context.getSystemService(TelephonyManager::class.java)
    private val subscriptions = context.getSystemService(SubscriptionManager::class.java)
    private val audio = context.getSystemService(AudioManager::class.java)
    private val executor: Executor = Executors.newSingleThreadExecutor { r -> Thread(r, "tether-calls") }

    private val tracker = CallTracker { UUID.randomUUID().toString() }
    private val pushMutex = Mutex()
    @Volatile private var lastSent: List<Call>? = null
    private var lastFlags: Pair<Boolean, Boolean>? = null
    private val lookups = ConcurrentHashMap<String, Deferred<CallerLookup.Caller>>()
    @Volatile private var ringMutedBySilence = false

    private val throttle = PushThrottle(
        scope, Protocol.CALL_STATE_MIN_INTERVAL_MS, clock = { SystemClock.elapsedRealtime() },
        onError = { TLog.e(TAG, "call state push failed", it) },
    ) { pushState() }

    // ---- Fallback sources --------------------------------------------------------------

    private class Sim(val subId: Int, val tm: TelephonyManager, val callback: TelephonyCallback, val model: TelephonyCallModel)

    private val sims = LinkedHashMap<Int, Sim>()
    private var watching = false
    private val keyCounter = java.util.concurrent.atomic.AtomicLong()

    private val subscriptionsListener = object : SubscriptionManager.OnSubscriptionsChangedListener() {
        override fun onSubscriptionsChanged() = rebuildSims()
    }

    private val phoneStateReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action != TelephonyManager.ACTION_PHONE_STATE_CHANGED) return
            @Suppress("DEPRECATION")
            val number = intent.getStringExtra(TelephonyManager.EXTRA_INCOMING_NUMBER) ?: return
            val state = when (intent.getStringExtra(TelephonyManager.EXTRA_STATE)) {
                TelephonyManager.EXTRA_STATE_RINGING -> TelephonyCallModel.RINGING
                TelephonyManager.EXTRA_STATE_OFFHOOK -> TelephonyCallModel.OFFHOOK
                else -> return
            }
            val sub = intent.getIntExtra(SubscriptionManager.EXTRA_SUBSCRIPTION_INDEX, -1)
            val now = SystemClock.elapsedRealtime()
            synchronized(sims) {
                val target = sims[sub] ?: sims.values.singleOrNull()
                if (target != null) target.model.onNumber(state, number, now)
                else sims.values.forEach { it.model.onNumber(state, number, now) }
            }
            throttle.request()
        }
    }

    private val micReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (tracker.hasLiveCalls) throttle.request()
        }
    }

    private val deviceListener = AudioManager.OnCommunicationDeviceChangedListener { if (tracker.hasLiveCalls) throttle.request() }

    init {
        // The companion service may be bound without any session; keep ids consistent anyway.
        scope.launch {
            CompanionCalls.version.collect { if (CompanionCalls.bound || tracker.hasLiveCalls) throttle.request() }
        }
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (!enabled(session)) return
        startWatching()
        val current = lastSent?.filter { it.status != CallStatus.CALL_STATUS_ENDED }.orEmpty()
        if (current.isNotEmpty()) {
            session.send { seq -> Envelope(seq = seq, call_state = CallState(calls = current, can_control = canControl(), can_dial = canDial())) }
        } else if (CompanionCalls.bound) {
            throttle.request()
        }
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it !== session && enabled(it) } != false) stopWatching()
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val cmd = envelope.call_command ?: return false
        val requestId = cmd.request_id.take(64)
        if (!enabled(session)) {
            reply(session, requestId, false, "calls_disabled")
            return true
        }
        val peerId = session.peer?.deviceId.orEmpty()
        scope.launch {
            val (ok, error) = try {
                execute(session, peerId, cmd)
            } catch (e: CancellationException) {
                throw e
            } catch (e: SecurityException) {
                TLog.w(TAG, "${cmd.action} denied: ${e.message}")
                false to "permission_denied"
            } catch (e: Throwable) {
                TLog.e(TAG, "${cmd.action} crashed", e)
                false to "error: ${e.javaClass.simpleName}: ${e.message}"
            }
            TLog.i(TAG, "command ${cmd.action} (${requestId.take(8)}): ok=$ok $error")
            reply(session, requestId, ok, error)
            throttle.request()
        }
        return true
    }

    // ---- Commands -----------------------------------------------------------------------

    private suspend fun execute(session: Session, peerId: String, cmd: CallCommand): Pair<Boolean, String> {
        val companion = CompanionCalls.bound
        return when (cmd.action) {
            CallAction.CALL_ACTION_ANSWER, CallAction.CALL_ACTION_REJECT, CallAction.CALL_ACTION_HANGUP -> control(cmd, companion)
            CallAction.CALL_ACTION_DIAL -> dial(session, cmd)
            CallAction.CALL_ACTION_MUTE -> mute(cmd.on, companion)
            CallAction.CALL_ACTION_ROUTE -> route(peerId, cmd.route, companion)
            CallAction.CALL_ACTION_SILENCE -> silence()
            CallAction.CALL_ACTION_UNSPECIFIED -> false to "unsupported_action"
        }
    }

    @SuppressLint("MissingPermission") // ANSWER_PHONE_CALLS checked below
    private suspend fun control(cmd: CallCommand, companion: Boolean): Pair<Boolean, String> {
        val entries = tracker.liveEntries()
        val target = if (cmd.call_id.isNotEmpty()) {
            entries.firstOrNull { it.id == cmd.call_id } ?: return false to "unknown_call"
        } else when (cmd.action) {
            CallAction.CALL_ACTION_HANGUP -> entries.firstOrNull { it.raw.status == CallStatus.CALL_STATUS_ACTIVE || it.raw.status == CallStatus.CALL_STATUS_DIALING }
                ?: entries.firstOrNull()
            else -> entries.firstOrNull { it.raw.status == CallStatus.CALL_STATUS_RINGING }
        } ?: return false to "no_call"
        val ringing = target.raw.status == CallStatus.CALL_STATUS_RINGING
        if (cmd.action != CallAction.CALL_ACTION_HANGUP && !ringing) return false to "not_ringing"

        if (companion) {
            val call = target.raw.key as? android.telecom.Call ?: return false to "unknown_call"
            withContext(Dispatchers.Main) {
                when (cmd.action) {
                    CallAction.CALL_ACTION_ANSWER -> call.answer(VideoProfile.STATE_AUDIO_ONLY)
                    CallAction.CALL_ACTION_REJECT -> call.reject(false, null)
                    else -> call.disconnect()
                }
            }
            return true to ""
        }
        if (!Permissions.granted(context, Manifest.permission.ANSWER_PHONE_CALLS)) return false to "permission_denied"
        val tc = telecom ?: return false to "no_telecom"
        return withContext(Dispatchers.IO) {
            @Suppress("DEPRECATION")
            when (cmd.action) {
                CallAction.CALL_ACTION_ANSWER -> {
                    tc.acceptRingingCall(VideoProfile.STATE_AUDIO_ONLY)
                    true to ""
                }
                // endCall() rejects a ringing call first, otherwise ends the foreground call.
                else -> if (tc.endCall()) true to "" else false to "end_call_failed"
            }
        }
    }

    @SuppressLint("MissingPermission") // CALL_PHONE checked below
    private suspend fun dial(session: Session, cmd: CallCommand): Pair<Boolean, String> {
        if (session.peer?.has("calls.dial") != true) return false to "dial_disabled"
        if (!Permissions.callPhone(context)) return false to "permission_denied"
        val number = cmd.number.trim()
        if (!CallMapping.isDialable(number)) return false to "invalid_number"
        val tc = telecom ?: return false to "no_telecom"
        // Which SIM: the one asked for, Telecom's default, or an error the desktop can act on
        // (SimMapping.chooseForDial). Never a silent fallback to another SIM, never a chooser on the phone.
        val accounts = subIds.callAccounts()
        val choice = SimMapping.chooseForDial(cmd.sub_id, accounts?.map { it.second }, subIds.hasDefaultCallAccount())
        val handle = when (choice) {
            is SimMapping.DialChoice.Account -> accounts?.getOrNull(choice.index)?.first ?: return false to SimMapping.ERROR_UNKNOWN_SIM
            SimMapping.DialChoice.TelecomDefault -> null
            is SimMapping.DialChoice.Refuse -> return false to choice.code
        }
        val extras = Bundle()
        if (handle != null) extras.putParcelable(TelecomManager.EXTRA_PHONE_ACCOUNT_HANDLE, handle)
        val now = SystemClock.elapsedRealtime()
        synchronized(sims) {
            val sim = handle?.let { sims[cmd.sub_id] }
            if (sim != null) sim.model.notePendingDial(number, now) else sims.values.forEach { it.model.notePendingDial(number, now) }
        }
        withContext(Dispatchers.IO) { tc.placeCall(Uri.fromParts("tel", number, null), extras) }
        return true to ""
    }

    private suspend fun mute(on: Boolean, companion: Boolean): Pair<Boolean, String> {
        if (!tracker.hasLiveCalls) return false to "no_call"
        if (companion) {
            withContext(Dispatchers.Main) { CompanionCalls.setMuted(on) }
            return true to ""
        }
        val am = audio ?: return false to "no_audio"
        return withContext(Dispatchers.IO) {
            am.isMicrophoneMute = on
            if (am.isMicrophoneMute == on) true to "" else false to "mute_failed"
        }
    }

    private suspend fun route(peerId: String, route: AudioRoute, companion: Boolean): Pair<Boolean, String> {
        if (!companion) return false to "route_unsupported"
        if (!tracker.hasLiveCalls) return false to "no_call"
        val types = CallMapping.endpointTypesFor(route)
        if (types.isEmpty()) return false to "invalid_route"
        val available = CompanionCalls.endpoints
        val candidates = types.flatMap { t -> available.filter { it.endpointType == t } }
        val wantedName = if (route == AudioRoute.AUDIO_ROUTE_BLUETOOTH) peerBtName(peerId) else null
        val target = candidates.firstOrNull { wantedName != null && it.endpointName.toString().equals(wantedName, ignoreCase = true) }
            ?: candidates.firstOrNull()
            ?: return false to "route_unavailable"
        val error = withTimeoutOrNull(ROUTE_TIMEOUT_MS) {
            suspendCancellableCoroutine<String> { cont ->
                val started = CompanionCalls.requestEndpoint(target, executor) { err -> if (cont.isActive) cont.resume(err.orEmpty()) }
                if (!started && cont.isActive) cont.resume("route_unsupported")
            }
        } ?: return false to "route_timeout"
        return if (error.isEmpty()) true to "" else false to error
    }

    @SuppressLint("MissingPermission")
    private suspend fun silence(): Pair<Boolean, String> {
        if (tracker.liveEntries().none { it.raw.status == CallStatus.CALL_STATUS_RINGING }) return false to "not_ringing"
        val tc = telecom ?: return false to "no_telecom"
        return withContext(Dispatchers.IO) {
            try {
                tc.silenceRinger()
                true to ""
            } catch (e: SecurityException) {
                // silenceRinger needs MODIFY_PHONE_STATE or the dialer role. Muting the ring stream
                // needs DND access (it may change the ringer mode); undone when ringing stops.
                val am = audio
                if (am != null && Permissions.notificationPolicy(context)) {
                    am.adjustStreamVolume(AudioManager.STREAM_RING, AudioManager.ADJUST_MUTE, 0)
                    ringMutedBySilence = true
                    true to ""
                } else {
                    false to "silence_unsupported"
                }
            }
        }
    }

    private suspend fun reply(session: Session, requestId: String, ok: Boolean, error: String) {
        try {
            session.send { seq -> Envelope(seq = seq, call_command_result = CallCommandResult(request_id = requestId, ok = ok, error = error)) }
        } catch (e: IOException) {
            TLog.d(TAG, "cannot deliver command result: ${e.message}")
        }
    }

    // ---- State ------------------------------------------------------------------------

    private suspend fun pushState() = pushMutex.withLock {
        val companion = CompanionCalls.bound
        val raws = if (companion) {
            withContext(Dispatchers.Main) { companionRaws() }
        } else {
            synchronized(sims) { sims.values.flatMap { it.model.calls() } }
        }
        tracker.update(raws)
        val entries = tracker.snapshot()
        val (muted, route, btDevice) = audioState(companion)
        val calls = entries.map { e ->
            val caller = caller(e.raw.number)
            Call(
                id = e.id,
                number = e.raw.number,
                display_name = caller?.name?.ifEmpty { null } ?: displayNames[e.raw.key].orEmpty(),
                photo_hash = caller?.photoHash.orEmpty(),
                status = e.raw.status,
                direction = e.raw.direction,
                start_ms = wallClock(e.raw.startMs, companion),
                connected_ms = if (e.raw.connectedMs > 0) wallClock(e.raw.connectedMs, companion) else 0,
                sub_id = e.raw.subId,
                muted = muted,
                route = route,
                bt_device = btDevice,
            )
        }
        val flags = canControl() to canDial()
        if (CallStatePolicy.shouldSend(lastSent, calls, lastFlags, flags)) {
            val state = CallState(calls = calls, can_control = flags.first, can_dial = flags.second)
            val targets = engine?.pairedSessions()?.filter { enabled(it) }.orEmpty()
            for (s in targets) {
                try {
                    s.send { seq -> Envelope(seq = seq, call_state = state) }
                } catch (e: IOException) {
                    TLog.d(TAG, "call state to ${s.peer?.name} failed: ${e.message}")
                }
            }
            if (targets.isNotEmpty()) TLog.d(TAG, "call state: ${calls.joinToString { "${it.id.take(6)}=${it.status}" }}")
            lastSent = calls
            lastFlags = flags
        }
        tracker.commit()
        if (!tracker.hasLiveCalls) {
            lookups.clear()
            displayNames.clear()
            if (ringMutedBySilence) restoreRing()
        } else if (ringMutedBySilence && entries.none { it.raw.status == CallStatus.CALL_STATUS_RINGING }) {
            restoreRing()
        }
    }

    /** CNAP / conference labels from Telecom, by source key. */
    private val displayNames = ConcurrentHashMap<Any, String>()

    private fun companionRaws(): List<RawCall> = CompanionCalls.calls().mapNotNull { call ->
        val d = call.details ?: return@mapNotNull null
        val status = CallMapping.status(d.state) ?: return@mapNotNull null
        val number = if (d.handlePresentation == TelecomManager.PRESENTATION_ALLOWED) d.handle?.schemeSpecificPart.orEmpty() else ""
        d.callerDisplayName?.takeIf { it.isNotBlank() && d.callerDisplayNamePresentation == TelecomManager.PRESENTATION_ALLOWED }
            ?.let { displayNames[call] = it }
        RawCall(
            key = call,
            number = number,
            status = status,
            direction = CallMapping.direction(d.callDirection),
            startMs = d.creationTimeMillis,
            connectedMs = d.connectTimeMillis.coerceAtLeast(0),
            subId = subIds.subIdFor(d.accountHandle),
        )
    }

    /** Telecom times are wall clock already; fallback times are elapsedRealtime (monotonic). */
    private fun wallClock(t: Long, companion: Boolean): Long =
        if (companion) t else System.currentTimeMillis() - (SystemClock.elapsedRealtime() - t)

    private fun audioState(companion: Boolean): Triple<Boolean, AudioRoute, String> {
        if (companion) {
            val ep = CompanionCalls.endpoint
            val route = ep?.let { CallMapping.routeForEndpoint(it.endpointType) } ?: AudioRoute.AUDIO_ROUTE_UNSPECIFIED
            val name = if (route == AudioRoute.AUDIO_ROUTE_BLUETOOTH) ep?.endpointName?.toString().orEmpty() else ""
            return Triple(CompanionCalls.muted, route, name)
        }
        val am = audio ?: return Triple(false, AudioRoute.AUDIO_ROUTE_UNSPECIFIED, "")
        val device: AudioDeviceInfo? = runCatching { am.communicationDevice }.getOrNull()
        val route = device?.let { CallMapping.routeForAudioDevice(it.type) } ?: AudioRoute.AUDIO_ROUTE_UNSPECIFIED
        val name = if (route == AudioRoute.AUDIO_ROUTE_BLUETOOTH) device?.productName?.toString().orEmpty() else ""
        return Triple(runCatching { am.isMicrophoneMute }.getOrDefault(false), route, name)
    }

    private suspend fun caller(number: String): CallerLookup.Caller? {
        if (number.isEmpty()) return null
        val d = lookups.computeIfAbsent(number) {
            scope.async(Dispatchers.IO) { lookup.lookup(number) }.also { it.invokeOnCompletion { throttle.request() } }
        }
        if (d.isCompleted) return runCatching { d.getCompleted() }.getOrNull()
        return withTimeoutOrNull(LOOKUP_WAIT_MS) { d.await() }
    }

    private fun restoreRing() {
        ringMutedBySilence = false
        runCatching { audio?.adjustStreamVolume(AudioManager.STREAM_RING, AudioManager.ADJUST_UNMUTE, 0) }
    }

    private fun canControl(): Boolean = CompanionCalls.bound || Permissions.granted(context, Manifest.permission.ANSWER_PHONE_CALLS)
    private fun canDial(): Boolean = Permissions.callPhone(context)

    // ---- Watching (fallback) ------------------------------------------------------------

    private fun startWatching() {
        synchronized(sims) {
            if (watching) return
            watching = true
        }
        runCatching { subscriptions?.addOnSubscriptionsChangedListener(executor, subscriptionsListener) }
        rebuildSims()
        runCatching {
            context.registerReceiver(phoneStateReceiver, IntentFilter(TelephonyManager.ACTION_PHONE_STATE_CHANGED), Context.RECEIVER_EXPORTED)
        }.onFailure { TLog.w(TAG, "phone state receiver failed", it) }
        runCatching {
            context.registerReceiver(micReceiver, IntentFilter(AudioManager.ACTION_MICROPHONE_MUTE_CHANGED), Context.RECEIVER_EXPORTED)
        }
        runCatching { audio?.addOnCommunicationDeviceChangedListener(executor, deviceListener) }
        TLog.i(TAG, "watching calls (companion=${CompanionCalls.bound}, sims=${synchronized(sims) { sims.keys.toList() }})")
    }

    private fun stopWatching() {
        synchronized(sims) {
            if (!watching) return
            watching = false
        }
        runCatching { subscriptions?.removeOnSubscriptionsChangedListener(subscriptionsListener) }
        runCatching { context.unregisterReceiver(phoneStateReceiver) }
        runCatching { context.unregisterReceiver(micReceiver) }
        runCatching { audio?.removeOnCommunicationDeviceChangedListener(deviceListener) }
        synchronized(sims) {
            sims.values.forEach { runCatching { it.tm.unregisterTelephonyCallback(it.callback) } }
            sims.clear()
        }
        // Forget fallback calls without emitting ENDED to a later session that never saw them.
        scope.launch {
            pushMutex.withLock {
                if (!CompanionCalls.bound) {
                    tracker.update(emptyList())
                    tracker.commit()
                }
                lastSent = null
                lastFlags = null
            }
        }
        TLog.i(TAG, "stopped watching calls")
    }

    @SuppressLint("MissingPermission") // READ_PHONE_STATE checked first
    private fun rebuildSims() {
        if (!Permissions.phoneState(context)) return
        val tm0 = telephony ?: return
        val active = try {
            subscriptions?.activeSubscriptionInfoList.orEmpty().map { it.subscriptionId }
        } catch (e: SecurityException) {
            emptyList()
        }
        val wanted = active.ifEmpty { listOf(-1) }
        synchronized(sims) {
            if (!watching) return
            sims.keys.filter { it !in wanted }.forEach { id -> sims.remove(id)?.let { runCatching { it.tm.unregisterTelephonyCallback(it.callback) } } }
            for (subId in wanted) {
                if (subId in sims) continue
                val tm = if (subId >= 0) tm0.createForSubscriptionId(subId) else tm0
                val model = TelephonyCallModel(subId) { "t$subId-${keyCounter.incrementAndGet()}" }
                val cb = object : TelephonyCallback(), TelephonyCallback.CallStateListener {
                    override fun onCallStateChanged(state: Int) {
                        synchronized(sims) { model.onState(state, SystemClock.elapsedRealtime()) }
                        throttle.request()
                    }
                }
                try {
                    tm.registerTelephonyCallback(executor, cb)
                    sims[subId] = Sim(subId, tm, cb, model)
                } catch (e: SecurityException) {
                    TLog.w(TAG, "call state callback denied for sub $subId: ${e.message}")
                } catch (e: Exception) {
                    TLog.w(TAG, "call state callback failed for sub $subId", e)
                }
            }
        }
    }

    private fun enabled(session: Session): Boolean =
        session.peer?.has("calls") == true && settings.state.value?.syncCalls != false && Permissions.calls(context)

    private companion object {
        const val TAG = "Calls"
        const val LOOKUP_WAIT_MS = 250L
        const val ROUTE_TIMEOUT_MS = 3_000L
    }
}
