// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.enhance

import android.Manifest
import android.content.Context
import android.database.ContentObserver
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import org.tether.android.core.Permissions
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.AdbLink
import org.tether.proto.v1.AdbWifiState
import org.tether.proto.v1.Envelope
import java.io.IOException

/**
 * App side of the enhanced tier (docs/reference/protocol.md "Enhanced tier", ADR-0016), capability
 * `enhance`:
 *
 * - `AdbWifiState` on connect and whenever developer options, USB debugging or Wireless
 *   debugging change;
 * - `AdbWifiRequest`: switch Wireless debugging, possible only with WRITE_SECURE_SETTINGS
 *   (granted over adb by the shell helper), answered with the state either way;
 * - `AdbLink`: echo of the one-time token the desktop sent through adb to
 *   [AdbLinkReceiver], which ties that adb device to this paired session.
 *
 * The shell helper itself (org.tether.shell) is a separate process with its own protocol.
 */
class EnhanceFeature(private val context: Context, private val scope: CoroutineScope) : Feature {
    private var engine: EngineContext? = null
    private var observing = false

    /** A token that arrived while no desktop was connected, kept briefly for the next session. */
    private var pendingToken: String? = null
    private var pendingAt = 0L

    private val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
        override fun onChange(selfChange: Boolean) {
            scope.launch { broadcastState() }
        }
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (session.peer?.has(CAPABILITY) != true) return
        observe()
        sendState(session)
        val token = takePending() ?: return
        sendLink(session, token)
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it.peer?.has(CAPABILITY) == true } == true) stopObserving()
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val request = envelope.adb_wifi_request ?: return false
        if (session.peer?.has(CAPABILITY) != true) return true
        if (canChange()) {
            try {
                Settings.Global.putInt(context.contentResolver, ADB_WIFI_ENABLED, if (request.enable) 1 else 0)
                TLog.i(TAG, "wireless debugging set to ${request.enable} for ${session.peer?.name}")
            } catch (e: SecurityException) {
                TLog.w(TAG, "adb_wifi_enabled refused: ${e.message}")
            }
        } else {
            TLog.i(TAG, "AdbWifiRequest ignored (no WRITE_SECURE_SETTINGS)")
        }
        // The observer also fires on a real change; the protocol wants an answer in any case.
        sendState(session)
        return true
    }

    /**
     * Called by [AdbLinkReceiver]. Sends the token to every connected desktop that speaks
     * `enhance`; the daemon that issued it recognises it, the others ignore it.
     */
    fun onAdbLink(token: String) {
        scope.launch {
            val sessions = engine?.pairedSessions().orEmpty().filter { it.peer?.has(CAPABILITY) == true }
            if (sessions.isEmpty()) {
                synchronized(this@EnhanceFeature) {
                    pendingToken = token
                    pendingAt = SystemClock.elapsedRealtime()
                }
                TLog.i(TAG, "adb link token kept until a desktop connects")
                return@launch
            }
            for (s in sessions) {
                sendLink(s, token)
                // WRITE_SECURE_SETTINGS may have been granted since the last state was sent.
                sendState(s)
            }
        }
    }

    fun current(): AdbWifiState = AdbWifiState(
        developer_options = global(Settings.Global.DEVELOPMENT_SETTINGS_ENABLED),
        usb_debugging = global(Settings.Global.ADB_ENABLED),
        wireless_debugging = global(ADB_WIFI_ENABLED),
        can_change = canChange(),
    )

    private fun canChange(): Boolean = Permissions.granted(context, Manifest.permission.WRITE_SECURE_SETTINGS)

    private fun global(key: String): Boolean =
        runCatching { Settings.Global.getInt(context.contentResolver, key, 0) != 0 }.getOrDefault(false)

    @Synchronized
    private fun takePending(): String? {
        val token = pendingToken ?: return null
        pendingToken = null
        return token.takeIf { SystemClock.elapsedRealtime() - pendingAt <= PENDING_TTL_MS }
    }

    private suspend fun sendLink(session: Session, token: String) {
        try {
            session.send { seq -> Envelope(seq = seq, adb_link = AdbLink(token = token)) }
            TLog.i(TAG, "AdbLink sent to ${session.peer?.name}")
        } catch (e: IOException) {
            TLog.d(TAG, "AdbLink to ${session.peer?.name} failed")
        }
    }

    private suspend fun sendState(session: Session) {
        val state = current()
        try {
            session.send { seq -> Envelope(seq = seq, adb_wifi_state = state) }
        } catch (e: IOException) {
            TLog.d(TAG, "AdbWifiState to ${session.peer?.name} failed")
        }
    }

    private suspend fun broadcastState() {
        for (s in engine?.pairedSessions().orEmpty().filter { it.peer?.has(CAPABILITY) == true }) sendState(s)
    }

    @Synchronized
    private fun observe() {
        if (observing) return
        val resolver = context.contentResolver
        for (key in listOf(Settings.Global.DEVELOPMENT_SETTINGS_ENABLED, Settings.Global.ADB_ENABLED, ADB_WIFI_ENABLED)) {
            resolver.registerContentObserver(Settings.Global.getUriFor(key), false, observer)
        }
        observing = true
    }

    @Synchronized
    private fun stopObserving() {
        if (!observing) return
        context.contentResolver.unregisterContentObserver(observer)
        observing = false
    }

    companion object {
        const val CAPABILITY = "enhance"
        private const val TAG = "Enhance"

        /** `Settings.Global.ADB_WIFI_ENABLED` is hidden; the key is stable since Android 11. */
        private const val ADB_WIFI_ENABLED = "adb_wifi_enabled"
        private const val PENDING_TTL_MS = 60_000L
    }
}
