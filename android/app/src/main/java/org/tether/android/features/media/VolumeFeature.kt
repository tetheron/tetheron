// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.media

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.PhoneVolume
import org.tether.proto.v1.SetPhoneVolume
import org.tether.proto.v1.VolumeLevel
import org.tether.proto.v1.VolumeStream
import java.io.IOException

/** `PhoneVolume` on connect/change and `SetPhoneVolume` via [AudioManager]. */
class VolumeFeature(private val context: Context, private val scope: CoroutineScope) : Feature {
    private var engine: EngineContext? = null
    private val audio = context.getSystemService(AudioManager::class.java)
    private var registered = false
    private var pushJob: Job? = null

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == VOLUME_CHANGED_ACTION || intent.action == AudioManager.RINGER_MODE_CHANGED_ACTION) schedulePush()
        }
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (session.peer?.has("volume") != true) return
        register()
        session.send { seq -> Envelope(seq = seq, phone_volume = snapshot()) }
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it.peer?.has("volume") == true } == true) unregister()
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val req = envelope.set_phone_volume ?: return false
        if (session.peer?.has("volume") != true) return true
        apply(req)
        // Always re-push so the desktop sees the effective level (DND may have refused).
        session.send { seq -> Envelope(seq = seq, phone_volume = snapshot()) }
        return true
    }

    private fun apply(req: SetPhoneVolume) {
        val stream = toAndroid(req.stream) ?: return
        val max = audio.getStreamMaxVolume(stream)
        val level = req.level.coerceIn(0, max)
        try {
            audio.setStreamVolume(stream, level, 0)
        } catch (e: SecurityException) {
            // Changing ring/notification volume while DND is on needs notification-policy access.
            TLog.w(TAG, "volume change refused for ${req.stream}: ${e.message}")
        } catch (e: Exception) {
            TLog.w(TAG, "volume change failed", e)
        }
    }

    fun snapshot(): PhoneVolume = PhoneVolume(
        streams = STREAMS.map { (wire, android) ->
            VolumeLevel(
                stream = wire,
                level = runCatching { audio.getStreamVolume(android) }.getOrDefault(0),
                max = runCatching { audio.getStreamMaxVolume(android) }.getOrDefault(0),
                muted = runCatching { audio.isStreamMute(android) }.getOrDefault(false),
            )
        },
    )

    private fun register() {
        if (registered) return
        val filter = IntentFilter().apply {
            addAction(VOLUME_CHANGED_ACTION)
            addAction(AudioManager.RINGER_MODE_CHANGED_ACTION)
        }
        try {
            context.registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED)
            registered = true
        } catch (e: Exception) {
            TLog.w(TAG, "cannot register volume receiver", e)
        }
    }

    private fun unregister() {
        if (!registered) return
        runCatching { context.unregisterReceiver(receiver) }
        registered = false
    }

    private fun schedulePush() {
        synchronized(this) {
            if (pushJob?.isActive == true) return
            pushJob = scope.launch {
                delay(DEBOUNCE_MS)
                val snap = snapshot()
                for (s in engine?.pairedSessions().orEmpty().filter { it.peer?.has("volume") == true }) {
                    try {
                        s.send { seq -> Envelope(seq = seq, phone_volume = snap) }
                    } catch (e: IOException) {
                        TLog.d(TAG, "PhoneVolume to ${s.peer?.name} failed")
                    }
                }
            }
        }
    }

    private companion object {
        const val TAG = "Volume"
        const val DEBOUNCE_MS = 150L
        /** Hidden platform broadcast; stable since API 1 (`AudioManager.VOLUME_CHANGED_ACTION`). */
        const val VOLUME_CHANGED_ACTION = "android.media.VOLUME_CHANGED_ACTION"

        val STREAMS = listOf(
            VolumeStream.VOLUME_STREAM_MUSIC to AudioManager.STREAM_MUSIC,
            VolumeStream.VOLUME_STREAM_RING to AudioManager.STREAM_RING,
            VolumeStream.VOLUME_STREAM_CALL to AudioManager.STREAM_VOICE_CALL,
            VolumeStream.VOLUME_STREAM_NOTIFICATION to AudioManager.STREAM_NOTIFICATION,
            VolumeStream.VOLUME_STREAM_ALARM to AudioManager.STREAM_ALARM,
        )

        fun toAndroid(stream: VolumeStream): Int? = STREAMS.firstOrNull { it.first == stream }?.second
    }
}
