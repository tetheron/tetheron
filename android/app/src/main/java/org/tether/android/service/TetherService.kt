// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.service

import android.app.ForegroundServiceStartNotAllowedException
import android.app.Notification
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.tether.android.AppGraph
import org.tether.android.R
import org.tether.android.core.TLog
import org.tether.android.features.misc.ClipboardSendActivity
import org.tether.android.transport.SessionState
import org.tether.android.ui.MainActivity

/**
 * Foreground service (type `connectedDevice`) that keeps the engine, discovery and
 * network monitoring alive. No wake locks: sockets wake us when data arrives.
 */
class TetherService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private lateinit var network: NetworkMonitor
    private var started = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        NotificationChannels.create(this)
        network = NetworkMonitor(this) {
            AppGraph.engine.onNetworkChanged()
            AppGraph.nsd.restart()
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (!started) {
            if (!startForegroundSafely()) {
                stopSelf()
                return START_NOT_STICKY
            }
            started = true
            AppGraph.engine.start()
            AppGraph.battery.startMonitoring()
            AppGraph.beacon.startListening()
            AppGraph.nsd.start()
            network.start()
            observeStateForNotification()
            scope.launch { AppGraph.updates.runSchedule() }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        network.stop()
        AppGraph.nsd.stop()
        AppGraph.beacon.stopListening()
        AppGraph.battery.stopMonitoring()
        AppGraph.engine.stop()
        scope.cancel()
        super.onDestroy()
    }

    private fun startForegroundSafely(): Boolean = try {
        ServiceCompat.startForeground(
            this,
            NOTIFICATION_ID,
            buildNotification(getString(R.string.status_connecting)),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
        )
        true
    } catch (e: ForegroundServiceStartNotAllowedException) {
        TLog.w(TAG, "foreground start not allowed right now", e)
        false
    } catch (e: SecurityException) {
        TLog.e(TAG, "missing foreground service permission", e)
        false
    }

    private fun observeStateForNotification() {
        scope.launch {
            val connectedNames = AppGraph.engine.sessions.flatMapLatest { sessions ->
                if (sessions.isEmpty()) flowOf(emptyList())
                else combine(sessions.values.map { it.state }) { states ->
                    states.filterIsInstance<SessionState.Paired>().map { it.peer.name }
                }
            }
            combine(connectedNames, AppGraph.trust.desktops) { names, trusted -> names to trusted.size }
                .distinctUntilChanged()
                .collect { (names, pairedCount) ->
                    val text = when {
                        names.size == 1 -> getString(R.string.status_connected_one, names[0])
                        names.size > 1 -> getString(R.string.status_connected_many, names.size)
                        pairedCount == 0 -> getString(R.string.status_no_paired)
                        else -> getString(R.string.status_disconnected)
                    }
                    getSystemService(android.app.NotificationManager::class.java)
                        .notify(NOTIFICATION_ID, buildNotification(text))
                }
        }
    }

    private fun buildNotification(text: String): Notification {
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val stop = PendingIntent.getService(
            this, 1, Intent(this, TetherService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        // Android 10+ only lets a focused window read the clipboard, so this opens a translucent
        // activity that reads it and sends it (docs/reference/protocol.md "Clipboard and share").
        val sendClipboard = PendingIntent.getActivity(
            this, 3, Intent(this, ClipboardSendActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Builder(this, NotificationChannels.STATUS)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle(getString(R.string.app_name))
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .addAction(0, getString(R.string.action_send_clipboard), sendClipboard)
            .addAction(0, getString(R.string.action_stop), stop)
            .build()
    }

    companion object {
        private const val TAG = "Service"
        const val NOTIFICATION_ID = 1
        const val ACTION_STOP = "org.tether.android.action.STOP"

        fun start(context: Context) {
            try {
                ContextCompat.startForegroundService(context, Intent(context, TetherService::class.java))
            } catch (e: ForegroundServiceStartNotAllowedException) {
                TLog.w(TAG, "cannot start foreground service from this context", e)
            } catch (e: IllegalStateException) {
                TLog.w(TAG, "cannot start foreground service", e)
            }
        }

        fun stop(context: Context) {
            val intent = Intent(context, TetherService::class.java)
            context.stopService(intent)
        }
    }
}
