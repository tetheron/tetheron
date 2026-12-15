// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.misc

import android.Manifest
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiInfo
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.telephony.SignalStrength
import android.telephony.SubscriptionManager
import android.telephony.TelephonyCallback
import android.telephony.TelephonyDisplayInfo
import android.telephony.TelephonyManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.tether.android.R
import org.tether.android.core.Permissions
import org.tether.android.features.calls.SimMapping
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.Connectivity
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.SimInfo
import java.io.IOException
import java.util.concurrent.Executor

/**
 * `Connectivity{sims, wifi_ssid, wifi_level, airplane_mode}` on connect and on change,
 * throttled to one push per 10 s. Per-SIM signal and network type via
 * [TelephonyCallback]; Wi-Fi via a [ConnectivityManager] callback (the SSID needs
 * location permission, which onboarding never asks for; "" without it).
 */
class ConnectivityFeature(private val context: Context, private val scope: CoroutineScope) : Feature {
    private var engine: EngineContext? = null
    private val mainExecutor = Executor { Handler(Looper.getMainLooper()).post(it) }
    private val cm = context.getSystemService(ConnectivityManager::class.java)
    private val wifi = context.getSystemService(WifiManager::class.java)
    private val subs = context.getSystemService(SubscriptionManager::class.java)
    private val telephony = context.getSystemService(TelephonyManager::class.java)

    private class SimState(val subId: Int, val slotIndex: Int, val tm: TelephonyManager, val callback: TelephonyCallback) {
        @Volatile var level = 0
        @Volatile var networkType = ""
    }

    private val sims = LinkedHashMap<Int, SimState>()
    @Volatile private var wifiInfo: WifiInfo? = null
    @Volatile private var wifiConnected = false
    private var watching = false
    private var lastPush = 0L
    private var pushJob: Job? = null

    private val subscriptionsListener = object : SubscriptionManager.OnSubscriptionsChangedListener() {
        override fun onSubscriptionsChanged() = rebuildSims()
    }

    private inner class WifiCallback(flags: Int) : ConnectivityManager.NetworkCallback(flags) {
        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
            wifiConnected = true
            wifiInfo = caps.transportInfo as? WifiInfo
            schedulePush()
        }

        override fun onLost(network: Network) {
            wifiConnected = false
            wifiInfo = null
            schedulePush()
        }
    }

    /** FLAG_INCLUDE_LOCATION_INFO needs ACCESS_FINE_LOCATION; without it register plainly (RSSI still arrives, SSID stays ""). */
    private var wifiCallback: ConnectivityManager.NetworkCallback? = null

    private val airplaneReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == Intent.ACTION_AIRPLANE_MODE_CHANGED) schedulePush()
        }
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (!enabled(session)) return
        startWatching()
        session.send { seq -> Envelope(seq = seq, connectivity = snapshot()) }
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it.peer?.has("connectivity") == true } == true) stopWatching()
    }

    fun snapshot(): Connectivity {
        val dataSub = SubscriptionManager.getDefaultDataSubscriptionId()
        // Explicit check (lint-visible): subscription details need READ_PHONE_STATE.
        val phoneState = context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) == PackageManager.PERMISSION_GRANTED
        // Both SIMs of a dual-SIM phone (eSIM profiles included), ordered by slot so the list is stable.
        val simList = if (!phoneState) emptyList() else synchronized(sims) { sims.values.toList() }.sortedBy { it.slotIndex }.map { s ->
            val info = runCatching { subs.getActiveSubscriptionInfo(s.subId) }.getOrNull()
            val carrier = runCatching { s.tm.networkOperatorName }.getOrDefault("").orEmpty()
                .ifBlank { info?.carrierName?.toString().orEmpty() }
            SimInfo(
                sub_id = s.subId,
                carrier = carrier,
                network_type = s.networkType,
                level = s.level,
                data_active = s.subId == dataSub,
                display_name = SimMapping.displayName(info?.displayName?.toString(), carrier, s.slotIndex) { n ->
                    context.getString(R.string.sim_slot_label, n)
                },
            )
        }
        val info = wifiInfo
        val ssid = if (wifiConnected && info != null && Permissions.location(context)) {
            info.ssid.removeSurrounding("\"").takeUnless { it == WifiManager.UNKNOWN_SSID || it == "<unknown ssid>" }.orEmpty()
        } else ""
        val level = if (wifiConnected && info != null && info.rssi > -127) {
            runCatching { wifi.calculateSignalLevel(info.rssi) * 4 / wifi.maxSignalLevel.coerceAtLeast(1) }.getOrDefault(-1).coerceIn(0, 4)
        } else -1
        return Connectivity(
            sims = simList,
            wifi_ssid = ssid,
            wifi_level = level,
            airplane_mode = Settings.Global.getInt(context.contentResolver, Settings.Global.AIRPLANE_MODE_ON, 0) != 0,
        )
    }

    // ---- Watching --------------------------------------------------------------------

    private fun startWatching() {
        if (watching) return
        watching = true
        runCatching { subs.addOnSubscriptionsChangedListener(mainExecutor, subscriptionsListener) }
        rebuildSims()
        val flags = if (Permissions.location(context)) ConnectivityManager.NetworkCallback.FLAG_INCLUDE_LOCATION_INFO else 0
        val cb = WifiCallback(flags)
        runCatching {
            cm.registerNetworkCallback(NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_WIFI).build(), cb)
            wifiCallback = cb
        }.onFailure { TLog.w(TAG, "wifi callback failed", it) }
        runCatching { context.registerReceiver(airplaneReceiver, IntentFilter(Intent.ACTION_AIRPLANE_MODE_CHANGED), Context.RECEIVER_EXPORTED) }
    }

    private fun stopWatching() {
        if (!watching) return
        watching = false
        runCatching { subs.removeOnSubscriptionsChangedListener(subscriptionsListener) }
        wifiCallback?.let { runCatching { cm.unregisterNetworkCallback(it) } }
        wifiCallback = null
        runCatching { context.unregisterReceiver(airplaneReceiver) }
        synchronized(sims) {
            sims.values.forEach { runCatching { it.tm.unregisterTelephonyCallback(it.callback) } }
            sims.clear()
        }
    }

    private fun rebuildSims() {
        if (context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) != PackageManager.PERMISSION_GRANTED) return
        val active = try {
            subs.activeSubscriptionInfoList.orEmpty()
        } catch (e: SecurityException) {
            emptyList()
        }
        synchronized(sims) {
            val wanted = active.map { it.subscriptionId }.toSet()
            sims.keys.filter { it !in wanted }.forEach { id -> sims.remove(id)?.let { runCatching { it.tm.unregisterTelephonyCallback(it.callback) } } }
            for (info in active) {
                val id = info.subscriptionId
                if (id in sims) continue
                val tm = telephony.createForSubscriptionId(id)
                lateinit var state: SimState
                val cb = object : TelephonyCallback(), TelephonyCallback.SignalStrengthsListener, TelephonyCallback.DisplayInfoListener {
                    override fun onSignalStrengthsChanged(signalStrength: SignalStrength) {
                        state.level = signalStrength.level.coerceIn(0, 4)
                        schedulePush()
                    }

                    override fun onDisplayInfoChanged(telephonyDisplayInfo: TelephonyDisplayInfo) {
                        state.networkType = networkTypeName(telephonyDisplayInfo.networkType, telephonyDisplayInfo.overrideNetworkType)
                        schedulePush()
                    }
                }
                state = SimState(id, info.simSlotIndex, tm, cb)
                state.level = runCatching { tm.signalStrength?.level ?: 0 }.getOrDefault(0).coerceIn(0, 4)
                state.networkType = runCatching { networkTypeName(tm.dataNetworkType, TelephonyDisplayInfo.OVERRIDE_NETWORK_TYPE_NONE) }.getOrDefault("")
                try {
                    tm.registerTelephonyCallback(mainExecutor, cb)
                } catch (e: SecurityException) {
                    TLog.w(TAG, "telephony callback denied for sub $id: ${e.message}")
                }
                sims[id] = state
            }
        }
        schedulePush()
    }

    private fun schedulePush() {
        synchronized(this) {
            if (pushJob?.isActive == true) return
            val wait = (lastPush + THROTTLE_MS - System.currentTimeMillis()).coerceAtLeast(0)
            pushJob = scope.launch {
                delay(wait)
                lastPush = System.currentTimeMillis()
                val snap = snapshot()
                for (s in engine?.pairedSessions().orEmpty().filter { enabled(it) }) {
                    try {
                        s.send { seq -> Envelope(seq = seq, connectivity = snap) }
                    } catch (e: IOException) {
                        TLog.d(TAG, "Connectivity to ${s.peer?.name} failed")
                    }
                }
            }
        }
    }

    private fun enabled(session: Session) = session.peer?.has("connectivity") == true && Permissions.phoneState(context)

    private companion object {
        const val TAG = "Connectivity"
        const val THROTTLE_MS = 10_000L

        fun networkTypeName(type: Int, override: Int): String = when (override) {
            TelephonyDisplayInfo.OVERRIDE_NETWORK_TYPE_NR_NSA, TelephonyDisplayInfo.OVERRIDE_NETWORK_TYPE_NR_ADVANCED -> "NR"
            TelephonyDisplayInfo.OVERRIDE_NETWORK_TYPE_LTE_CA, TelephonyDisplayInfo.OVERRIDE_NETWORK_TYPE_LTE_ADVANCED_PRO -> "LTE+"
            else -> when (type) {
                TelephonyManager.NETWORK_TYPE_NR -> "NR"
                TelephonyManager.NETWORK_TYPE_LTE -> "LTE"
                TelephonyManager.NETWORK_TYPE_HSPAP -> "HSPA+"
                TelephonyManager.NETWORK_TYPE_HSPA, TelephonyManager.NETWORK_TYPE_HSDPA, TelephonyManager.NETWORK_TYPE_HSUPA -> "HSPA"
                TelephonyManager.NETWORK_TYPE_UMTS -> "UMTS"
                TelephonyManager.NETWORK_TYPE_EDGE -> "EDGE"
                TelephonyManager.NETWORK_TYPE_GPRS -> "GPRS"
                TelephonyManager.NETWORK_TYPE_GSM -> "GSM"
                TelephonyManager.NETWORK_TYPE_TD_SCDMA -> "TD-SCDMA"
                TelephonyManager.NETWORK_TYPE_IWLAN -> "IWLAN"
                TelephonyManager.NETWORK_TYPE_CDMA, TelephonyManager.NETWORK_TYPE_1xRTT -> "CDMA"
                TelephonyManager.NETWORK_TYPE_EVDO_0, TelephonyManager.NETWORK_TYPE_EVDO_A, TelephonyManager.NETWORK_TYPE_EVDO_B, TelephonyManager.NETWORK_TYPE_EHRPD -> "EVDO"
                else -> ""
            }
        }
    }
}
