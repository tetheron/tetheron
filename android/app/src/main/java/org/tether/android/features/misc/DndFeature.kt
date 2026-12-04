// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.misc

import android.app.NotificationManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.DndFilter
import org.tether.proto.v1.DndState
import org.tether.proto.v1.Envelope
import java.io.IOException

/**
 * Do-not-disturb mirror (docs/reference/protocol.md "DND, ring, connectivity"): `DndState` on
 * connect/change; `SetDnd` applied only with notification-policy access, otherwise the
 * current state is re-pushed.
 */
class DndFeature(private val context: Context, private val scope: CoroutineScope) : Feature {
    private var engine: EngineContext? = null
    private val nm = context.getSystemService(NotificationManager::class.java)
    private var registered = false

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                NotificationManager.ACTION_INTERRUPTION_FILTER_CHANGED,
                NotificationManager.ACTION_NOTIFICATION_POLICY_ACCESS_GRANTED_CHANGED,
                -> scope.launch { broadcast() }
            }
        }
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (session.peer?.has("dnd") != true) return
        register()
        session.send { seq -> Envelope(seq = seq, dnd_state = current()) }
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it.peer?.has("dnd") == true } == true) unregister()
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val req = envelope.set_dnd ?: return false
        if (session.peer?.has("dnd") != true) return true
        val target = toAndroid(req.filter)
        if (target != null && nm.isNotificationPolicyAccessGranted) {
            try {
                nm.setInterruptionFilter(target)
            } catch (e: SecurityException) {
                TLog.w(TAG, "setInterruptionFilter refused: ${e.message}")
            }
        } else {
            TLog.i(TAG, "SetDnd ignored (policy access=${nm.isNotificationPolicyAccessGranted})")
        }
        // Re-push whether or not it changed; the receiver also fires on a real change.
        session.send { seq -> Envelope(seq = seq, dnd_state = current()) }
        return true
    }

    fun current(): DndState = DndState(
        filter = fromAndroid(runCatching { nm.currentInterruptionFilter }.getOrDefault(NotificationManager.INTERRUPTION_FILTER_UNKNOWN)),
        can_change = nm.isNotificationPolicyAccessGranted,
    )

    private suspend fun broadcast() {
        val state = current()
        for (s in engine?.pairedSessions().orEmpty().filter { it.peer?.has("dnd") == true }) {
            try {
                s.send { seq -> Envelope(seq = seq, dnd_state = state) }
            } catch (e: IOException) {
                TLog.d(TAG, "DndState to ${s.peer?.name} failed")
            }
        }
    }

    private fun register() {
        if (registered) return
        val filter = IntentFilter().apply {
            addAction(NotificationManager.ACTION_INTERRUPTION_FILTER_CHANGED)
            addAction(NotificationManager.ACTION_NOTIFICATION_POLICY_ACCESS_GRANTED_CHANGED)
        }
        runCatching { context.registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED) }
            .onSuccess { registered = true }
            .onFailure { TLog.w(TAG, "cannot register DND receiver", it) }
    }

    private fun unregister() {
        if (!registered) return
        runCatching { context.unregisterReceiver(receiver) }
        registered = false
    }

    private companion object {
        const val TAG = "Dnd"

        fun fromAndroid(filter: Int): DndFilter = when (filter) {
            NotificationManager.INTERRUPTION_FILTER_ALL -> DndFilter.DND_FILTER_ALL
            NotificationManager.INTERRUPTION_FILTER_PRIORITY -> DndFilter.DND_FILTER_PRIORITY
            NotificationManager.INTERRUPTION_FILTER_ALARMS -> DndFilter.DND_FILTER_ALARMS
            NotificationManager.INTERRUPTION_FILTER_NONE -> DndFilter.DND_FILTER_NONE
            else -> DndFilter.DND_FILTER_UNSPECIFIED
        }

        fun toAndroid(filter: DndFilter): Int? = when (filter) {
            DndFilter.DND_FILTER_ALL -> NotificationManager.INTERRUPTION_FILTER_ALL
            DndFilter.DND_FILTER_PRIORITY -> NotificationManager.INTERRUPTION_FILTER_PRIORITY
            DndFilter.DND_FILTER_ALARMS -> NotificationManager.INTERRUPTION_FILTER_ALARMS
            DndFilter.DND_FILTER_NONE -> NotificationManager.INTERRUPTION_FILTER_NONE
            DndFilter.DND_FILTER_UNSPECIFIED -> null
        }
    }
}
