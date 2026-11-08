// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.notifications

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import okio.ByteString.Companion.toByteString
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.Blob
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.NotificationRemoved
import java.io.IOException

/**
 * Wire side of notification sync: snapshot on connect, live events, blob serving and
 * desktop → phone action/dismiss handling.
 */
class NotificationFeature(
    private val bridge: NotificationBridge,
    private val icons: IconCache,
    private val settings: SettingsRepository,
    private val scope: CoroutineScope,
) : Feature {
    private var engine: EngineContext? = null

    override fun attach(engine: EngineContext) {
        this.engine = engine
        scope.launch {
            bridge.events.collect { event ->
                if (settings.state.value?.syncNotifications == false) return@collect
                val frame: (Long) -> Envelope = when (event) {
                    is NotificationEvent.Posted -> { seq -> Envelope(seq = seq, notification_posted = event.notification) }
                    is NotificationEvent.Removed -> { seq ->
                        Envelope(seq = seq, notification_removed = NotificationRemoved(key = event.key, reason = event.reason))
                    }
                }
                broadcast(frame)
            }
        }
        // Toggling sync: on → resend snapshot; off → retract everything we forwarded.
        scope.launch {
            var first = true
            settings.flow.map { it.syncNotifications }.distinctUntilChanged().collect { enabled ->
                if (first) {
                    first = false
                    return@collect
                }
                if (enabled) {
                    val snap = bridge.snapshot()
                    for (s in targets()) runCatching { sendSnapshot(s, snap) }
                } else {
                    val keys = bridge.forwardedKeys()
                    for (s in targets()) {
                        for (k in keys) {
                            runCatching { s.send { seq -> Envelope(seq = seq, notification_removed = NotificationRemoved(key = k, reason = 0)) } }
                        }
                    }
                }
            }
        }
    }

    override suspend fun onPaired(session: Session) {
        if (session.peer?.has("notifications") != true) return
        if (settings.current().syncNotifications.not()) return
        sendSnapshot(session, bridge.snapshot())
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        when {
            envelope.blob_request != null -> {
                val hash = envelope.blob_request.hash
                val data = icons.get(hash)
                session.send { seq ->
                    Envelope(
                        seq = seq,
                        blob = if (data != null) Blob(hash = hash, mime = "image/png", data_ = data.toByteString())
                        else Blob(hash = hash, not_found = true),
                    )
                }
                return true
            }
            envelope.notification_action != null -> {
                val req = envelope.notification_action
                val ok = bridge.performAction(req.key, req.index, req.reply_text)
                if (!ok) TLog.w(TAG, "action ${req.index} on ${req.key} could not be performed")
                return true
            }
            envelope.notification_dismiss != null -> {
                bridge.dismiss(envelope.notification_dismiss.key)
                return true
            }
        }
        return false
    }

    private fun targets(): List<Session> =
        engine?.pairedSessions()?.filter { it.peer?.has("notifications") == true }.orEmpty()

    private suspend fun broadcast(frame: (Long) -> Envelope) {
        for (s in targets()) {
            try {
                s.send(frame)
            } catch (e: IOException) {
                TLog.d(TAG, "send to ${s.peer?.name} failed: ${e.message}")
            }
        }
    }

    private suspend fun sendSnapshot(session: Session, snapshot: List<org.tether.proto.v1.NotificationPosted>) {
        for (n in snapshot) {
            session.send { seq -> Envelope(seq = seq, notification_posted = n) }
        }
        TLog.i(TAG, "sent ${snapshot.size} active notifications to ${session.peer?.name}")
    }

    private companion object {
        const val TAG = "NotifFeature"
    }
}
