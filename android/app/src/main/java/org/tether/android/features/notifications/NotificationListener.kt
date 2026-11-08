// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.notifications

import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import org.tether.android.AppGraph
import org.tether.android.core.TLog

/**
 * System-bound listener. Does nothing but forward to the process-level
 * [NotificationBridge]; the bridge owns all state so the engine keeps working across
 * listener rebinds.
 */
class NotificationListener : NotificationListenerService() {

    private val bridge: NotificationBridge get() = AppGraph.notifications

    override fun onListenerConnected() {
        instance = this
        val current = try {
            activeNotifications
        } catch (e: SecurityException) {
            TLog.w(TAG, "activeNotifications denied", e)
            null
        }
        bridge.onListenerConnected(current, runCatching { currentRanking }.getOrNull())
    }

    override fun onListenerDisconnected() {
        if (instance === this) instance = null
        bridge.onListenerDisconnected()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification, rankingMap: RankingMap?) {
        bridge.onPosted(sbn, rankingMap)
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification, rankingMap: RankingMap?, reason: Int) {
        bridge.onRemoved(sbn, reason)
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        super.onDestroy()
    }

    companion object {
        private const val TAG = "NotifListener"

        @Volatile
        var instance: NotificationListener? = null
            private set
    }
}
