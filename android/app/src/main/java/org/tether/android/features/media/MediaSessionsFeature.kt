// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.media

import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.tether.android.core.Permissions
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.core.sha256
import org.tether.android.core.toHex
import org.tether.android.features.blobs.BlobStore
import org.tether.android.features.notifications.NotificationListener
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.MediaAction
import org.tether.proto.v1.MediaSession
import org.tether.proto.v1.MediaSessions
import java.io.IOException

/**
 * Mirrors active media sessions (docs/reference/protocol.md "Media sessions and volume") via
 * [MediaSessionManager] with the notification listener's component as the key. Pushes
 * `MediaSessions` on connect and on change (throttled to 2/s); album art goes through
 * the [BlobStore] and is fetched with `BlobRequest`.
 */
class MediaSessionsFeature(
    private val context: Context,
    private val blobs: BlobStore,
    private val settings: SettingsRepository,
    private val scope: CoroutineScope,
) : Feature {
    private var engine: EngineContext? = null
    private val manager = context.getSystemService(MediaSessionManager::class.java)
    private val listenerComponent = ComponentName(context, NotificationListener::class.java)
    private val mainHandler = Handler(Looper.getMainLooper())
    private val pm: PackageManager = context.packageManager

    private class Tracked(val controller: MediaController, val callback: MediaController.Callback, val id: String)

    private val tracked = LinkedHashMap<String, Tracked>()
    private var watching = false
    private var lastPush = 0L
    private var pushJob: Job? = null

    private val sessionsListener = MediaSessionManager.OnActiveSessionsChangedListener { controllers -> rebuild(controllers.orEmpty()) }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (!enabled(session)) return
        withContext(Dispatchers.Main) { startWatching() }
        val snapshot = withContext(Dispatchers.Default) { snapshot() }
        session.send { seq -> Envelope(seq = seq, media_sessions = snapshot) }
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it.peer?.has("media") == true } == true) {
            withContext(Dispatchers.Main) { stopWatching() }
        }
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val cmd = envelope.media_command ?: return false
        if (!enabled(session)) return true
        val t = synchronized(tracked) { tracked[cmd.session_id] } ?: run {
            TLog.d(TAG, "command for unknown session ${cmd.session_id}")
            return true
        }
        val tc = t.controller.transportControls
        val state = t.controller.playbackState?.state
        try {
            when (cmd.action) {
                MediaAction.MEDIA_ACTION_PLAY -> tc.play()
                MediaAction.MEDIA_ACTION_PAUSE -> tc.pause()
                MediaAction.MEDIA_ACTION_TOGGLE -> if (state == PlaybackState.STATE_PLAYING) tc.pause() else tc.play()
                MediaAction.MEDIA_ACTION_NEXT -> tc.skipToNext()
                MediaAction.MEDIA_ACTION_PREV -> tc.skipToPrevious()
                MediaAction.MEDIA_ACTION_STOP -> tc.stop()
                MediaAction.MEDIA_ACTION_SEEK -> tc.seekTo(cmd.position_ms)
                MediaAction.MEDIA_ACTION_UNSPECIFIED -> Unit
            }
        } catch (e: Exception) {
            TLog.w(TAG, "media command failed", e)
        }
        return true
    }

    // ---- Watching --------------------------------------------------------------------

    private fun startWatching() {
        if (watching) return
        if (!Permissions.notificationListener(context)) return
        try {
            manager.addOnActiveSessionsChangedListener(sessionsListener, listenerComponent, mainHandler)
            rebuild(manager.getActiveSessions(listenerComponent))
            watching = true
        } catch (e: SecurityException) {
            TLog.w(TAG, "media sessions need notification access: ${e.message}")
        } catch (e: Exception) {
            TLog.w(TAG, "cannot watch media sessions", e)
        }
    }

    private fun stopWatching() {
        if (!watching) return
        runCatching { manager.removeOnActiveSessionsChangedListener(sessionsListener) }
        synchronized(tracked) {
            tracked.values.forEach { runCatching { it.controller.unregisterCallback(it.callback) } }
            tracked.clear()
        }
        watching = false
    }

    /** Main thread. Registers callbacks for new controllers, drops gone ones, pushes. */
    private fun rebuild(controllers: List<MediaController>) {
        synchronized(tracked) {
            val seen = HashSet<String>()
            val ordered = LinkedHashMap<String, Tracked>()
            for (c in controllers) {
                val id = idOf(c)
                seen += id
                val existing = tracked[id]
                if (existing != null) {
                    ordered[id] = existing
                    continue
                }
                val cb = object : MediaController.Callback() {
                    override fun onPlaybackStateChanged(state: PlaybackState?) = schedulePush()
                    override fun onMetadataChanged(metadata: MediaMetadata?) = schedulePush()
                    override fun onSessionDestroyed() = schedulePush()
                }
                try {
                    c.registerCallback(cb, mainHandler)
                } catch (e: Exception) {
                    continue
                }
                ordered[id] = Tracked(c, cb, id)
            }
            for ((id, t) in tracked) if (id !in seen) runCatching { t.controller.unregisterCallback(t.callback) }
            tracked.clear()
            tracked.putAll(ordered)
        }
        schedulePush()
    }

    private fun schedulePush() {
        synchronized(this) {
            if (pushJob?.isActive == true) return
            val wait = (lastPush + MIN_INTERVAL_MS - System.currentTimeMillis()).coerceAtLeast(0)
            pushJob = scope.launch {
                delay(wait)
                lastPush = System.currentTimeMillis()
                val snapshot = snapshot()
                for (s in engine?.pairedSessions().orEmpty().filter { enabled(it) }) {
                    try {
                        s.send { seq -> Envelope(seq = seq, media_sessions = snapshot) }
                    } catch (e: IOException) {
                        TLog.d(TAG, "MediaSessions to ${s.peer?.name} failed")
                    }
                }
            }
        }
    }

    // ---- Mapping ---------------------------------------------------------------------

    /** First entry is the active one: playing beats paused beats the system's order. */
    fun snapshot(): MediaSessions {
        val list = synchronized(tracked) { tracked.values.toList() }
        val mapped = list.mapNotNull { t -> runCatching { map(t) }.getOrNull() }
        val sorted = mapped.sortedWith(compareByDescending<MediaSession> { it.playing }.thenByDescending { it.title.isNotEmpty() })
        return MediaSessions(sessions = sorted)
    }

    private fun map(t: Tracked): MediaSession {
        val c = t.controller
        val state = c.playbackState
        val meta = c.metadata
        val actions = state?.actions ?: 0L
        val playing = state?.state == PlaybackState.STATE_PLAYING
        val position = state?.position?.coerceAtLeast(0) ?: 0L
        val updated = state?.lastPositionUpdateTime ?: 0L
        // lastPositionUpdateTime is on the elapsedRealtime clock; convert to wall-clock ms.
        val positionTs = if (updated > 0) System.currentTimeMillis() - (SystemClock.elapsedRealtime() - updated) else System.currentTimeMillis()
        val speed = state?.playbackSpeed?.takeIf { it > 0f } ?: if (playing) 1f else 0f
        return MediaSession(
            id = t.id,
            package_ = c.packageName,
            app_name = appLabel(c.packageName),
            title = meta?.text(MediaMetadata.METADATA_KEY_TITLE).orIfEmpty { meta?.text(MediaMetadata.METADATA_KEY_DISPLAY_TITLE).orEmpty() },
            artist = meta?.text(MediaMetadata.METADATA_KEY_ARTIST).orIfEmpty { meta?.text(MediaMetadata.METADATA_KEY_DISPLAY_SUBTITLE).orEmpty() },
            album = meta?.text(MediaMetadata.METADATA_KEY_ALBUM).orEmpty(),
            art_hash = artHash(t.id, meta),
            playing = playing,
            position_ms = position,
            position_ts_ms = positionTs,
            duration_ms = (meta?.getLong(MediaMetadata.METADATA_KEY_DURATION) ?: 0L).coerceAtLeast(0),
            can_seek = actions and PlaybackState.ACTION_SEEK_TO != 0L,
            can_next = actions and PlaybackState.ACTION_SKIP_TO_NEXT != 0L,
            can_prev = actions and PlaybackState.ACTION_SKIP_TO_PREVIOUS != 0L,
            can_pause = actions and (PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_PLAY_PAUSE) != 0L,
            can_play = actions and (PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PLAY_PAUSE) != 0L,
            playback_speed = speed,
        )
    }

    private fun MediaMetadata.text(key: String): String = getText(key)?.toString() ?: getString(key).orEmpty()
    private fun String?.orIfEmpty(other: () -> String): String = if (this.isNullOrEmpty()) other() else this

    /** SHA-256 of the encoded art, cached per (session, title/album) so we do not re-encode on every tick. */
    private fun artHash(sessionId: String, meta: MediaMetadata?): String {
        if (meta == null) return ""
        val key = "art:$sessionId:${meta.text(MediaMetadata.METADATA_KEY_ALBUM)}:${meta.text(MediaMetadata.METADATA_KEY_TITLE)}"
        blobs.hashForKey(key)?.let { return it }
        val bitmap: Bitmap = meta.getBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART)
            ?: meta.getBitmap(MediaMetadata.METADATA_KEY_ART)
            ?: meta.getBitmap(MediaMetadata.METADATA_KEY_DISPLAY_ICON)
            ?: return ""
        return try {
            val (bytes, mime) = BlobStore.encodeArt(bitmap)
            blobs.put(bytes, mime).also { blobs.rememberKey(key, it) }
        } catch (e: Exception) {
            ""
        }
    }

    private fun appLabel(pkg: String): String = try {
        pm.getApplicationLabel(pm.getApplicationInfo(pkg, 0)).toString()
    } catch (_: Exception) {
        pkg
    }

    private fun enabled(session: Session): Boolean =
        session.peer?.has("media") == true && settings.state.value?.syncMedia != false

    private companion object {
        const val TAG = "Media"
        const val MIN_INTERVAL_MS = 500L

        /** Stable per controller: package + session token identity. */
        fun idOf(c: MediaController): String =
            sha256("${c.packageName}|${c.sessionToken.hashCode()}".toByteArray()).toHex().take(16)
    }
}
