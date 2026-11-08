// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.battery

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.launch
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.Battery
import org.tether.proto.v1.Envelope
import java.io.IOException

/**
 * Reads ACTION_BATTERY_CHANGED (sticky) into a [Battery] flow and, as a [Feature],
 * sends it on connect and whenever level or charging state changes.
 */
class BatteryReporter(private val context: Context, private val scope: CoroutineScope) : Feature {
    private val _battery = MutableStateFlow<Battery?>(null)
    val battery: StateFlow<Battery?> = _battery.asStateFlow()

    private var engine: EngineContext? = null
    private var registered = false

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == Intent.ACTION_BATTERY_CHANGED) update(intent)
        }
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
        scope.launch {
            battery.filterNotNull().collect { b ->
                engine.pairedSessions().filter { it.peer?.has("battery") == true }.forEach { s ->
                    try {
                        s.send { seq -> Envelope(seq = seq, battery = b) }
                    } catch (e: IOException) {
                        TLog.d(TAG, "battery send failed: ${e.message}")
                    }
                }
            }
        }
    }

    @Synchronized
    fun startMonitoring() {
        if (registered) return
        val sticky = context.registerReceiver(receiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        registered = true
        sticky?.let { update(it) }
    }

    @Synchronized
    fun stopMonitoring() {
        if (!registered) return
        runCatching { context.unregisterReceiver(receiver) }
        registered = false
    }

    private fun update(intent: Intent) {
        val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
        val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, 100)
        if (level < 0 || scale <= 0) return
        val pct = (level * 100 / scale).coerceIn(0, 100)
        val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, BatteryManager.BATTERY_STATUS_UNKNOWN)
        val plugged = intent.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0)
        val charging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
            status == BatteryManager.BATTERY_STATUS_FULL || plugged != 0
        val low = intent.getBooleanExtra(BatteryManager.EXTRA_BATTERY_LOW, false)
        val next = Battery(level = pct, charging = charging, low = low)
        val prev = _battery.value
        if (prev == null || prev.level != next.level || prev.charging != next.charging || prev.low != next.low) {
            _battery.value = next
        }
    }

    override suspend fun onPaired(session: Session) {
        if (session.peer?.has("battery") != true) return
        val b = _battery.value ?: return
        session.send { seq -> Envelope(seq = seq, battery = b) }
    }

    private companion object {
        const val TAG = "Battery"
    }
}
