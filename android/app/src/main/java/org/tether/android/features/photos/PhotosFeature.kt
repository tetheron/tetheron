// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.photos

import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.database.ContentObserver
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import androidx.core.app.NotificationCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okio.ByteString.Companion.toByteString
import org.tether.android.R
import org.tether.android.core.Permissions
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.service.NotificationChannels
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.android.transport.StreamManager
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.MediaChanged
import org.tether.proto.v1.MediaDeleteResult
import org.tether.proto.v1.MediaItems
import org.tether.proto.v1.StreamPurpose
import org.tether.proto.v1.Thumbnail
import org.tether.proto.v1.TransferCancel
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap

/**
 * Gallery (docs/reference/protocol.md "Photos"): `MediaQuery`, `ThumbnailRequest`, `MediaFetch`
 * (MEDIA stream), `MediaDelete` (direct with all-files access, else a confirmation on
 * the phone), `MediaChanged` from a MediaStore observer throttled to one per 5 s.
 */
class PhotosFeature(
    private val context: Context,
    private val repo: PhotosRepository,
    private val streams: StreamManager,
    private val settings: SettingsRepository,
    private val scope: CoroutineScope,
) : Feature {
    class PendingDelete(val peerId: String, val requestId: String, val ids: List<Long>)

    private var engine: EngineContext? = null
    private var observing = false
    private var lastPush = 0L
    private var pushJob: Job? = null
    private val pendingDeletes = ConcurrentHashMap<String, PendingDelete>()

    private val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
        override fun onChange(selfChange: Boolean, uri: Uri?) = schedulePush()
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (enabled(session)) startObserving()
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it.peer?.has("photos") == true } == true) stopObserving()
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        when {
            envelope.media_query != null -> {
                val q = envelope.media_query
                val (items, more) = if (enabled(session)) withContext(Dispatchers.IO) { repo.query(q.kind, if (q.limit <= 0) 100 else q.limit, q.before_ms, q.album) } else emptyList<org.tether.proto.v1.MediaItem>() to false
                session.send { seq -> Envelope(seq = seq, media_items = MediaItems(request_id = q.request_id, items = items, more = more)) }
            }
            envelope.thumbnail_request != null -> {
                val req = envelope.thumbnail_request
                val id = req.id.toLongOrNull()
                val bytes = if (enabled(session) && id != null) withContext(Dispatchers.IO) { repo.thumbnail(id, req.max_px) } else null
                session.send { seq ->
                    Envelope(
                        seq = seq,
                        thumbnail = if (bytes != null) Thumbnail(id = req.id, max_px = req.max_px, mime = "image/jpeg", data_ = bytes.toByteString())
                        else Thumbnail(id = req.id, max_px = req.max_px, not_found = true),
                    )
                }
            }
            envelope.media_fetch != null -> {
                val req = envelope.media_fetch
                val peerId = session.peer?.deviceId ?: return true
                if (session.peer?.has("streams") != true) {
                    TLog.w(TAG, "MediaFetch from a peer without streams; ignored")
                    return true
                }
                if (!enabled(session)) {
                    cancel(session, req.request_id, "not_found")
                    return true
                }
                scope.launch { fetch(session, peerId, req.request_id, req.id) }
            }
            envelope.media_delete != null -> {
                val req = envelope.media_delete
                val peerId = session.peer?.deviceId ?: return true
                if (!enabled(session)) {
                    session.send { seq -> Envelope(seq = seq, media_delete_result = MediaDeleteResult(request_id = req.request_id, failed = req.ids)) }
                    return true
                }
                scope.launch { delete(session, peerId, req.request_id, req.ids) }
            }
            else -> return false
        }
        return true
    }

    private suspend fun fetch(session: Session, peerId: String, requestId: String, id: String) {
        val raw = id.toLongOrNull()
        val info = raw?.let { withContext(Dispatchers.IO) { repo.info(it) } }
        if (info == null) {
            cancel(session, requestId, "not_found")
            return
        }
        val result = streams.send(
            peerId, StreamPurpose.STREAM_PURPOSE_MEDIA, requestId, 0, info.size, info.name, info.mime,
            source = { repo.open(raw) ?: throw IOException("media vanished") },
        )
        result.onFailure { cancel(session, requestId, "error:${it.message}") }
    }

    private suspend fun cancel(session: Session, requestId: String, reason: String) {
        if (session.peer?.has("streams") != true) return
        runCatching { session.send { seq -> Envelope(seq = seq, transfer_cancel = TransferCancel(ref_id = requestId, index = 0, reason = reason)) } }
    }

    // ---- Delete ----------------------------------------------------------------------

    private suspend fun delete(session: Session, peerId: String, requestId: String, ids: List<String>) {
        val raw = ids.mapNotNull { it.toLongOrNull() }
        val bad = ids.filter { it.toLongOrNull() == null }
        if (raw.isEmpty()) {
            session.send { seq -> Envelope(seq = seq, media_delete_result = MediaDeleteResult(request_id = requestId, failed = ids)) }
            return
        }
        if (Permissions.allFilesAccess()) {
            val deleted = withContext(Dispatchers.IO) { repo.deleteDirect(raw) }
            val failed = bad + raw.filter { it !in deleted }.map { it.toString() }
            TLog.i(TAG, "deleted ${deleted.size}/${raw.size} directly for ${session.peer?.name}")
            session.send { seq -> Envelope(seq = seq, media_delete_result = MediaDeleteResult(request_id = requestId, deleted = deleted.map { it.toString() }, failed = failed)) }
            return
        }
        // Android wants the user to confirm on the phone: first result says so, the final one follows.
        pendingDeletes[requestId] = PendingDelete(peerId, requestId, raw)
        session.send { seq -> Envelope(seq = seq, media_delete_result = MediaDeleteResult(request_id = requestId, failed = bad, needs_confirmation = true)) }
        val intent = Intent(context, MediaDeleteActivity::class.java)
            .putExtra(MediaDeleteActivity.EXTRA_REQUEST, requestId)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) {
            runCatching { context.startActivity(intent) }.onFailure { postDeleteNotification(requestId, raw.size, session.peer?.name) }
        } else {
            postDeleteNotification(requestId, raw.size, session.peer?.name)
        }
    }

    fun pendingDelete(requestId: String): PendingDelete? = pendingDeletes[requestId]

    /** Called by [MediaDeleteActivity] after the system dialog. */
    fun onDeleteAnswered(requestId: String, confirmed: Boolean) {
        val p = pendingDeletes.remove(requestId) ?: return
        context.getSystemService(NotificationManager::class.java).cancel(DELETE_NOTIFICATION_BASE + requestId.hashCode().and(0xFFFF))
        scope.launch {
            val session = engine?.sessionFor(p.peerId) ?: return@launch
            val stillThere = if (confirmed) withContext(Dispatchers.IO) { p.ids.filter { repo.info(it) != null } } else p.ids
            val deleted = p.ids.filter { it !in stillThere }
            TLog.i(TAG, "delete $requestId: confirmed=$confirmed deleted=${deleted.size}")
            runCatching {
                session.send { seq ->
                    Envelope(seq = seq, media_delete_result = MediaDeleteResult(request_id = requestId, deleted = deleted.map { it.toString() }, failed = stillThere.map { it.toString() }))
                }
            }
        }
    }

    private fun postDeleteNotification(requestId: String, count: Int, from: String?) {
        val intent = Intent(context, MediaDeleteActivity::class.java).putExtra(MediaDeleteActivity.EXTRA_REQUEST, requestId)
        val pi = PendingIntent.getActivity(context, requestId.hashCode(), intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val n = NotificationCompat.Builder(context, NotificationChannels.TRANSFERS)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle(context.getString(R.string.photos_delete_title))
            .setContentText(
                context.resources.getQuantityString(
                    R.plurals.photos_delete_text, count, from ?: context.getString(R.string.common_your_pc_start), count,
                ),
            )
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setContentIntent(pi)
            .setAutoCancel(true)
            .setTimeoutAfter(5 * 60_000)
            .build()
        runCatching { context.getSystemService(NotificationManager::class.java).notify(DELETE_NOTIFICATION_BASE + requestId.hashCode().and(0xFFFF), n) }
    }

    // ---- Change hints ----------------------------------------------------------------

    private fun startObserving() {
        if (observing || !Permissions.photos(context)) return
        runCatching {
            context.contentResolver.registerContentObserver(MediaStore.Files.getContentUri(MediaStore.VOLUME_EXTERNAL), true, observer)
            observing = true
        }.onFailure { TLog.w(TAG, "cannot observe MediaStore", it) }
    }

    private fun stopObserving() {
        if (!observing) return
        runCatching { context.contentResolver.unregisterContentObserver(observer) }
        observing = false
    }

    private fun schedulePush() {
        synchronized(this) {
            if (pushJob?.isActive == true) return
            val wait = (lastPush + THROTTLE_MS - System.currentTimeMillis()).coerceAtLeast(0)
            pushJob = scope.launch {
                delay(wait)
                lastPush = System.currentTimeMillis()
                for (s in engine?.pairedSessions().orEmpty().filter { enabled(it) }) {
                    try {
                        s.send { seq -> Envelope(seq = seq, media_changed = MediaChanged()) }
                    } catch (e: IOException) {
                        TLog.d(TAG, "MediaChanged to ${s.peer?.name} failed")
                    }
                }
            }
        }
    }

    private fun enabled(session: Session) =
        session.peer?.has("photos") == true && settings.state.value?.syncPhotos != false && Permissions.photos(context)

    private companion object {
        const val TAG = "Photos"
        const val THROTTLE_MS = 5_000L
        const val DELETE_NOTIFICATION_BASE = 40_000
    }
}
