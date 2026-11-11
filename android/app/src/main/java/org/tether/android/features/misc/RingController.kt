// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.misc

import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.RingtoneManager
import android.os.VibrationAttributes
import android.os.VibrationEffect
import android.os.VibratorManager
import androidx.core.app.NotificationCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.tether.android.R
import org.tether.android.core.TLog
import org.tether.android.service.NotificationChannels
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.Envelope

/**
 * "Find my phone": plays the default alarm ringtone on the ALARM stream at maximum
 * volume with a vibration pattern, shows [RingActivity] full screen (via a full-screen
 * intent notification, or directly when the app is visible) and stops after 60 s, on
 * the Stop button, or on `RingPhone{start = false}`. The previous alarm volume is restored.
 */
class RingController(private val context: Context, private val scope: CoroutineScope) : Feature {
    private val _ringing = MutableStateFlow(false)
    val ringing: StateFlow<Boolean> = _ringing.asStateFlow()

    private val audio = context.getSystemService(AudioManager::class.java)
    private val nm = context.getSystemService(NotificationManager::class.java)
    private var player: MediaPlayer? = null
    private var previousVolume = -1
    private var timeout: Job? = null

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val req = envelope.ring_phone ?: return false
        if (session.peer?.has("ring") != true) return true
        TLog.i(TAG, "RingPhone start=${req.start} from ${session.peer?.name}")
        if (req.start) start() else stop()
        return true
    }

    fun start() {
        scope.launch(Dispatchers.Main) {
            if (_ringing.value) return@launch
            _ringing.value = true
            val previous = runCatching { audio.getStreamVolume(AudioManager.STREAM_ALARM) }.getOrDefault(-1)
            if (previousVolume < 0) previousVolume = previous
            val mp = withContext(Dispatchers.IO) { prepareSound() }
            // stop() may have run while we were preparing: never leave a player behind.
            if (!_ringing.value) {
                mp?.let { releasePlayer(it) }
                restoreVolume()
                return@launch
            }
            player?.let { releasePlayer(it) }
            player = mp
            runCatching { mp?.start() }
            startVibration()
            showUi()
            timeout?.cancel()
            timeout = scope.launch {
                delay(MAX_RING_MS)
                stop(force = true)
            }
        }
    }

    /** Stops everything; [force] also tears down any player left over from a lost race. */
    fun stop(force: Boolean = false) {
        scope.launch(Dispatchers.Main) {
            val wasRinging = _ringing.value
            _ringing.value = false
            timeout?.cancel()
            timeout = null
            // Release unconditionally: a player may exist even when the flag was already false.
            player?.let { releasePlayer(it) }
            player = null
            runCatching { context.getSystemService(VibratorManager::class.java)?.defaultVibrator?.cancel() }
            restoreVolume()
            nm.cancel(NOTIFICATION_ID)
            if (wasRinging || force) TLog.i(TAG, "ring stopped")
        }
    }

    private fun restoreVolume() {
        if (previousVolume >= 0) {
            runCatching { audio.setStreamVolume(AudioManager.STREAM_ALARM, previousVolume, 0) }
            previousVolume = -1
        }
    }

    private fun releasePlayer(mp: MediaPlayer) {
        runCatching { if (mp.isPlaying) mp.stop() }
        runCatching { mp.release() }
    }

    /** Prepares (does not start) the looping alarm player at maximum alarm volume. */
    private fun prepareSound(): MediaPlayer? {
        try {
            runCatching { audio.setStreamVolume(AudioManager.STREAM_ALARM, audio.getStreamMaxVolume(AudioManager.STREAM_ALARM), 0) }
            val uri = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM)
                ?: RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE)
                ?: return null
            val mp = MediaPlayer()
            mp.setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_ALARM)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                    .build(),
            )
            mp.setDataSource(context, uri)
            mp.isLooping = true
            mp.prepare()
            return mp
        } catch (e: Exception) {
            TLog.w(TAG, "cannot prepare alarm", e)
            return null
        }
    }

    private fun startVibration() {
        try {
            val vibrator = context.getSystemService(VibratorManager::class.java)?.defaultVibrator ?: return
            val effect = VibrationEffect.createWaveform(longArrayOf(0, 600, 300, 600, 800), 0)
            val attrs = VibrationAttributes.createForUsage(VibrationAttributes.USAGE_ALARM)
            vibrator.vibrate(effect, attrs)
        } catch (e: Exception) {
            TLog.d(TAG, "vibration unavailable: ${e.message}")
        }
    }

    private fun showUi() {
        val intent = Intent(context, RingActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val fullScreen = PendingIntent.getActivity(context, 10, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val stop = PendingIntent.getActivity(
            context, 11, Intent(context, RingActivity::class.java).setAction(RingActivity.ACTION_STOP).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val n = NotificationCompat.Builder(context, NotificationChannels.RING)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle(context.getString(R.string.ring_title))
            .setContentText(context.getString(R.string.ring_text))
            .setPriority(NotificationCompat.PRIORITY_MAX)
            .setCategory(NotificationCompat.CATEGORY_ALARM)
            .setOngoing(true)
            .setSilent(true)
            .setContentIntent(fullScreen)
            .setFullScreenIntent(fullScreen, true)
            .addAction(0, context.getString(R.string.action_stop), stop)
            .build()
        try {
            nm.notify(NOTIFICATION_ID, n)
        } catch (e: SecurityException) {
            TLog.w(TAG, "cannot post ring notification", e)
        }
        // Background activity starts are blocked; the full-screen intent handles the locked /
        // screen-off case. When the app is already visible, open the activity directly.
        if (ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
            runCatching { context.startActivity(intent) }
        }
    }

    companion object {
        private const val TAG = "Ring"
        const val NOTIFICATION_ID = 20
        const val MAX_RING_MS = 60_000L
    }
}
