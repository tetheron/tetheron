// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.bluetooth

import android.annotation.SuppressLint
import android.app.NotificationManager
import android.app.PendingIntent
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothHeadset
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.SystemClock
import android.provider.Settings
import androidx.core.app.NotificationCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import org.tether.android.R
import org.tether.android.core.Permissions
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.features.calls.PushThrottle
import org.tether.android.service.NotificationChannels
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.BtIdentity
import org.tether.proto.v1.BtRequest
import org.tether.proto.v1.Envelope
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap

/**
 * Bluetooth identity and guided pairing (docs/reference/protocol.md "Bluetooth identity and
 * pairing", ADR-0015). Sends `BtIdentity` on connect and whenever adapter, bond or HFP
 * state changes; answers `BtRequest` with user guidance (nothing privileged is available
 * to a normal app: it cannot pair or connect HFP itself).
 */
class BluetoothFeature(
    private val context: Context,
    private val settings: SettingsRepository,
    private val scope: CoroutineScope,
) : Feature {
    /** What the home screen shows per paired PC. */
    data class Status(val permission: Boolean, val adapterOn: Boolean, val pcName: String, val bonded: Boolean, val hfpConnected: Boolean)

    private var engine: EngineContext? = null
    private val adapter: BluetoothAdapter? = context.getSystemService(BluetoothManager::class.java)?.adapter
    private val peers = ConcurrentHashMap<String, PeerBt>()
    private val differ = BtIdentityDiffer()
    @Volatile private var headset: BluetoothHeadset? = null
    private var watching = false

    private val _status = MutableStateFlow<Map<String, Status>>(emptyMap())
    val status: StateFlow<Map<String, Status>> = _status.asStateFlow()

    private val throttle = PushThrottle(scope, PUSH_INTERVAL_MS, clock = { SystemClock.elapsedRealtime() }, onError = { TLog.e(TAG, "identity push failed", it) }) {
        pushAll()
    }

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            TLog.d(TAG, "event ${intent.action}")
            throttle.request()
        }
    }

    private val profileListener = object : BluetoothProfile.ServiceListener {
        override fun onServiceConnected(profile: Int, proxy: BluetoothProfile) {
            if (profile == BluetoothProfile.HEADSET) {
                headset = proxy as? BluetoothHeadset
                throttle.request()
            }
        }

        override fun onServiceDisconnected(profile: Int) {
            if (profile == BluetoothProfile.HEADSET) {
                headset = null
                throttle.request()
            }
        }
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    /** The desktop's Bluetooth name as it announced it (for ROUTE = BLUETOOTH and the UI). */
    fun peerName(peerId: String): String? = peers[peerId]?.name?.takeIf { it.isNotBlank() }

    override suspend fun onPaired(session: Session) {
        if (!enabled(session)) return
        startWatching()
        val peerId = session.peer?.deviceId ?: return
        differ.forget(peerId)
        sendIdentity(session, peerId)
    }

    override suspend fun onClosed(session: Session) {
        session.peer?.deviceId?.let { differ.forget(it) }
        if (engine?.pairedSessions()?.none { it !== session && enabled(it) } != false) stopWatching()
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val peerId = session.peer?.deviceId ?: return false
        when {
            envelope.bt_identity != null -> {
                if (!enabled(session)) return true
                val id = envelope.bt_identity
                val peer = PeerBt(
                    mac = BtIdentityModel.normalizeMac(id.mac).orEmpty(),
                    name = id.name.take(248),
                    enabled = id.enabled,
                    bonded = id.bonded_to_peer,
                )
                peers[peerId] = peer
                TLog.i(TAG, "desktop ${session.peer?.name}: bt name='${peer.name}' mac=${if (peer.mac.isEmpty()) "none" else peer.mac.take(8) + "…"} on=${peer.enabled} bonded=${peer.bonded}")
                sendIdentity(session, peerId)
            }
            envelope.bt_request != null -> {
                if (!enabled(session)) return true
                handleRequest(session, peerId, envelope.bt_request.kind)
            }
            else -> return false
        }
        return true
    }

    // ---- Requests ---------------------------------------------------------------------

    private suspend fun handleRequest(session: Session, peerId: String, kind: BtRequest.Kind) {
        val snap = withContext(Dispatchers.IO) { snapshot() }
        val identity = BtIdentityModel.identity(snap, peers[peerId]?.mac)
        val pcName = peers[peerId]?.name?.ifBlank { null } ?: session.peer?.name.orEmpty()
        TLog.i(TAG, "BtRequest $kind from ${session.peer?.name} (bonded=${identity.bonded_to_peer} hfp=${identity.hfp_connected})")
        when (kind) {
            BtRequest.Kind.KIND_PAIR -> when {
                !identity.enabled -> guide(
                    context.getString(R.string.bt_turn_on_title),
                    context.getString(R.string.bt_turn_on_text, pcName),
                    Intent(BluetoothAdapter.ACTION_REQUEST_ENABLE),
                )
                identity.bonded_to_peer -> Unit
                else -> {
                    val discoverable = if (Permissions.bluetoothAdvertise(context)) {
                        Intent(BluetoothAdapter.ACTION_REQUEST_DISCOVERABLE).putExtra(BluetoothAdapter.EXTRA_DISCOVERABLE_DURATION, DISCOVERABLE_S)
                    } else {
                        // One UI keeps the phone visible while its Bluetooth settings screen is open.
                        Intent(Settings.ACTION_BLUETOOTH_SETTINGS)
                    }
                    guide(context.getString(R.string.bt_pair_title, pcName), context.getString(R.string.bt_pair_text, pcName), discoverable, launchNow = true)
                }
            }
            BtRequest.Kind.KIND_CONNECT -> if (!identity.hfp_connected) {
                guide(
                    context.getString(R.string.bt_connect_title, pcName),
                    context.getString(R.string.bt_connect_text, pcName),
                    Intent(Settings.ACTION_BLUETOOTH_SETTINGS),
                )
            }
            BtRequest.Kind.KIND_UNSPECIFIED -> Unit
        }
        differ.forget(peerId)
        sendIdentity(session, peerId)
    }

    /** Posts a guidance notification; with [launchNow], also opens [intent] if Android allows it from here. */
    private fun guide(title: String, text: String, intent: Intent, launchNow: Boolean = false) {
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val pi = PendingIntent.getActivity(context, NOTIFICATION_ID, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val n = NotificationCompat.Builder(context, NotificationChannels.PAIRING)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setContentIntent(pi)
            .setAutoCancel(true)
            .setTimeoutAfter(GUIDE_TIMEOUT_MS)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .build()
        try {
            context.getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, n)
        } catch (e: SecurityException) {
            TLog.w(TAG, "cannot post Bluetooth guidance", e)
        }
        if (launchNow && canStartActivity()) {
            try {
                context.startActivity(intent)
            } catch (e: Exception) {
                TLog.d(TAG, "cannot open ${intent.action} directly: ${e.message}")
            }
        }
    }

    /** Background activity starts are allowed while visible or with "display over other apps". */
    private fun canStartActivity(): Boolean =
        Settings.canDrawOverlays(context) || ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)

    // ---- Identity -------------------------------------------------------------------------

    private suspend fun sendIdentity(session: Session, peerId: String) {
        val snap = withContext(Dispatchers.IO) { snapshot() }
        val identity = BtIdentityModel.identity(snap, peers[peerId]?.mac)
        publishStatus(peerId, snap, identity)
        if (!differ.offer(peerId, identity)) return
        try {
            session.send { seq -> Envelope(seq = seq, bt_identity = identity) }
            TLog.d(TAG, "identity to ${session.peer?.name}: on=${identity.enabled} bonded=${identity.bonded_to_peer} hfp=${identity.hfp_connected}")
        } catch (e: IOException) {
            differ.forget(peerId)
            TLog.d(TAG, "identity to ${session.peer?.name} failed: ${e.message}")
        }
    }

    private suspend fun pushAll() {
        for (s in engine?.pairedSessions()?.filter { enabled(it) }.orEmpty()) {
            val peerId = s.peer?.deviceId ?: continue
            sendIdentity(s, peerId)
        }
    }

    private fun publishStatus(peerId: String, snap: AdapterSnapshot, identity: BtIdentity) {
        val st = Status(
            permission = Permissions.bluetooth(context),
            adapterOn = identity.enabled,
            pcName = peers[peerId]?.name.orEmpty(),
            bonded = identity.bonded_to_peer,
            hfpConnected = identity.hfp_connected,
        )
        _status.update { it + (peerId to st) }
    }

    @SuppressLint("MissingPermission") // BLUETOOTH_CONNECT checked first; SecurityException handled
    private fun snapshot(): AdapterSnapshot {
        val a = adapter ?: return AdapterSnapshot.NONE
        if (!Permissions.bluetooth(context)) return AdapterSnapshot.NONE
        return try {
            val on = a.isEnabled
            val bonded = if (on) a.bondedDevices.orEmpty().mapNotNull { BtIdentityModel.normalizeMac(it.address) }.toSet() else emptySet()
            val hfp = if (on) headset?.connectedDevices.orEmpty().mapNotNull { BtIdentityModel.normalizeMac(it.address) }.toSet() else emptySet()
            AdapterSnapshot(present = true, enabled = on, name = a.name.orEmpty(), bonded = bonded, hfpConnected = hfp)
        } catch (e: SecurityException) {
            TLog.w(TAG, "Bluetooth state denied: ${e.message}")
            AdapterSnapshot.NONE
        }
    }

    private fun startWatching() {
        synchronized(this) {
            if (watching) return
            watching = true
        }
        val filter = IntentFilter().apply {
            addAction(BluetoothAdapter.ACTION_STATE_CHANGED)
            addAction(BluetoothAdapter.ACTION_LOCAL_NAME_CHANGED)
            addAction(BluetoothDevice.ACTION_BOND_STATE_CHANGED)
            addAction(BluetoothHeadset.ACTION_CONNECTION_STATE_CHANGED)
        }
        // Protected broadcasts sent by the Bluetooth process (its own uid, not system): must be exported.
        runCatching { context.registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED) }
            .onFailure { TLog.w(TAG, "Bluetooth receiver failed", it) }
        try {
            adapter?.getProfileProxy(context, profileListener, BluetoothProfile.HEADSET)
        } catch (e: SecurityException) {
            TLog.w(TAG, "headset proxy denied: ${e.message}")
        }
        TLog.i(TAG, "watching Bluetooth (adapter=${adapter != null})")
    }

    private fun stopWatching() {
        synchronized(this) {
            if (!watching) return
            watching = false
        }
        runCatching { context.unregisterReceiver(receiver) }
        headset?.let { h -> runCatching { adapter?.closeProfileProxy(BluetoothProfile.HEADSET, h) } }
        headset = null
    }

    private fun enabled(session: Session): Boolean =
        session.peer?.has("bluetooth") == true && settings.state.value?.bluetoothEnabled != false && Permissions.bluetooth(context)

    private companion object {
        const val TAG = "Bt"
        const val NOTIFICATION_ID = 30
        const val DISCOVERABLE_S = 120
        const val PUSH_INTERVAL_MS = 300L
        const val GUIDE_TIMEOUT_MS = 180_000L
    }
}
