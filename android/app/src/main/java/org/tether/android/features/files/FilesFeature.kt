// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.files

import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.tether.android.R
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.service.NotificationChannels
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Protocol
import java.io.File
import org.tether.android.transport.Session
import org.tether.android.transport.StreamManager
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.FileAccept
import org.tether.proto.v1.FileMeta
import org.tether.proto.v1.FileOffer
import org.tether.proto.v1.StreamPurpose
import org.tether.proto.v1.TransferCancel
import java.io.IOException
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * File transfer in both directions (docs/reference/protocol.md "Files"). Incoming offers are
 * auto-accepted (setting) or asked about via a notification; files land in
 * `Downloads/Tether/` through MediaStore. Outgoing transfers come from the share sheet
 * or the SAF picker and run on the app scope with a progress notification.
 */
class FilesFeature(
    private val context: Context,
    private val streams: StreamManager,
    private val settings: SettingsRepository,
    private val scope: CoroutineScope,
) : Feature {
    private var engine: EngineContext? = null
    private val nm = context.getSystemService(NotificationManager::class.java)

    private class Incoming(val peerId: String, val offer: FileOffer, val notificationId: Int) {
        val received = LongArray(offer.files.size)
        val done = AtomicInteger(0)
        val failed = ArrayList<String>()
        val uris = arrayOfNulls<Uri>(offer.files.size)
        @Volatile var cancelled = false
    }

    private class Outgoing(val peerId: String, val transferId: String, val files: List<Pair<Uri, FileMeta>>, val notificationId: Int) {
        val accept = CompletableDeferred<FileAccept>()
    }

    private val pendingOffers = ConcurrentHashMap<String, Incoming>()
    private val incoming = ConcurrentHashMap<String, Incoming>()
    private val outgoing = ConcurrentHashMap<String, Outgoing>()
    private val notificationIds = AtomicInteger(100)

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    /** Paired desktops that accept files. */
    fun targets(): List<Session> = engine?.pairedSessions().orEmpty().filter { enabled(it) }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        when {
            envelope.file_offer != null -> {
                val offer = envelope.file_offer
                val peerId = session.peer?.deviceId ?: return true
                if (!enabled(session)) {
                    reply(session, offer.transfer_id, false, "disabled")
                    return true
                }
                if (!Protocol.isValidRefId(offer.transfer_id) || offer.files.isEmpty() || offer.files.size > MAX_FILES_PER_OFFER) {
                    reply(session, offer.transfer_id.take(64), false, "error:bad offer")
                    return true
                }
                val inc = Incoming(peerId, offer, notificationIds.incrementAndGet())
                if (settings.current().autoAcceptFiles) {
                    accept(session, inc)
                } else {
                    pendingOffers[offer.transfer_id] = inc
                    askUser(inc, session.peer?.name ?: "PC")
                    scope.launch {
                        delay(Protocol.OFFER_TIMEOUT_MS)
                        if (pendingOffers.remove(offer.transfer_id) != null) nm.cancel(inc.notificationId)
                    }
                }
            }
            envelope.file_accept != null -> {
                val acc = envelope.file_accept
                outgoing[acc.transfer_id]?.accept?.complete(acc)
            }
            else -> return false
        }
        return true
    }

    // ---- Incoming --------------------------------------------------------------------

    /** Notification action result (Accept / Decline). */
    fun respond(transferId: String, accepted: Boolean) {
        val inc = pendingOffers.remove(transferId) ?: return
        nm.cancel(inc.notificationId)
        val session = engine?.sessionFor(inc.peerId)
        scope.launch {
            if (session == null) return@launch
            if (accepted) accept(session, inc) else reply(session, transferId, false, "user")
        }
    }

    private suspend fun accept(session: Session, inc: Incoming) {
        val id = inc.offer.transfer_id
        incoming[id] = inc
        reply(session, id, true, "")
        TLog.i(TAG, "accepting ${inc.offer.files.size} file(s) from ${session.peer?.name} ($id)")
        updateIncomingNotification(inc)
        inc.offer.files.forEachIndexed { index, meta ->
            val sink = DownloadSink(
                context.contentResolver, meta.name, meta.mime,
                onProgress = { bytes, _ ->
                    inc.received[index] = bytes
                    updateIncomingNotification(inc)
                },
                onDone = { uri, error ->
                    inc.uris[index] = uri
                    if (error != null) synchronized(inc.failed) { inc.failed += "${meta.name}: $error" }
                    if (inc.done.incrementAndGet() == inc.offer.files.size) finishIncoming(inc)
                    else updateIncomingNotification(inc)
                },
            )
            streams.expect(inc.peerId, id, index, meta.size, sink, timeoutMs = Protocol.OFFER_TIMEOUT_MS)
        }
    }

    private fun finishIncoming(inc: Incoming) {
        incoming.remove(inc.offer.transfer_id)
        val ok = inc.uris.count { it != null }
        val title = when {
            inc.failed.isEmpty() -> if (ok == 1) inc.offer.files[0].name else "$ok files received"
            ok == 0 -> "File transfer failed"
            else -> "$ok of ${inc.offer.files.size} files received"
        }
        val text = if (inc.failed.isEmpty()) "Saved to Downloads/Tether" else inc.failed.joinToString("; ")
        val open = inc.uris.firstOrNull { it != null }?.let { uri ->
            val mime = inc.offer.files[inc.uris.indexOf(uri)].mime.ifBlank { "*/*" }
            PendingIntent.getActivity(
                context, inc.notificationId,
                Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        }
        val n = NotificationCompat.Builder(context, NotificationChannels.TRANSFERS)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        post(inc.notificationId, n)
        TLog.i(TAG, "transfer ${inc.offer.transfer_id} finished: $ok ok, ${inc.failed.size} failed")
    }

    private fun updateIncomingNotification(inc: Incoming) {
        val total = inc.offer.files.sumOf { it.size }
        val got = inc.received.sum()
        val pct = if (total > 0) (got * 100 / total).toInt().coerceIn(0, 100) else 0
        val cancel = PendingIntent.getBroadcast(
            context, inc.notificationId,
            Intent(context, FileOfferReceiver::class.java).setAction(FileOfferReceiver.ACTION_CANCEL).putExtra(FileOfferReceiver.EXTRA_TRANSFER, inc.offer.transfer_id),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val n = NotificationCompat.Builder(context, NotificationChannels.TRANSFERS)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle(if (inc.offer.files.size == 1) "Receiving ${inc.offer.files[0].name}" else "Receiving ${inc.offer.files.size} files")
            .setContentText("${inc.done.get()}/${inc.offer.files.size} done · $pct%")
            .setProgress(100, pct, total <= 0)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .addAction(0, "Cancel", cancel)
            .build()
        post(inc.notificationId, n)
    }

    /** User cancelled an incoming transfer from the notification. */
    fun cancelIncoming(transferId: String) {
        val inc = incoming[transferId] ?: return
        inc.cancelled = true
        streams.cancelExpect(inc.peerId, transferId, null, "user")
    }

    private fun askUser(inc: Incoming, from: String) {
        fun action(act: String, code: Int) = PendingIntent.getBroadcast(
            context, inc.notificationId * 10 + code,
            Intent(context, FileOfferReceiver::class.java).setAction(act).putExtra(FileOfferReceiver.EXTRA_TRANSFER, inc.offer.transfer_id),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val names = inc.offer.files.joinToString(", ") { it.name }
        val size = formatSize(inc.offer.files.sumOf { it.size })
        val n = NotificationCompat.Builder(context, NotificationChannels.TRANSFERS)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle("$from wants to send ${inc.offer.files.size} file${if (inc.offer.files.size > 1) "s" else ""} ($size)")
            .setContentText(names)
            .setStyle(NotificationCompat.BigTextStyle().bigText(names))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setTimeoutAfter(Protocol.OFFER_TIMEOUT_MS)
            .addAction(0, "Accept", action(FileOfferReceiver.ACTION_ACCEPT, 1))
            .addAction(0, "Decline", action(FileOfferReceiver.ACTION_DECLINE, 2))
            .build()
        post(inc.notificationId, n)
    }

    private suspend fun reply(session: Session, transferId: String, accepted: Boolean, reason: String) {
        try {
            session.send { seq -> Envelope(seq = seq, file_accept = FileAccept(transfer_id = transferId, accepted = accepted, reason = reason)) }
        } catch (e: IOException) {
            TLog.d(TAG, "FileAccept failed: ${e.message}")
        }
    }

    // ---- Outgoing --------------------------------------------------------------------

    /**
     * Offers [uris] to [peerId] and streams them once accepted. Runs on the app scope.
     * `file://` URIs are local staging copies (share sheet); with [deleteAfter] they are
     * removed when the transfer ends.
     */
    fun sendFiles(peerId: String, uris: List<Uri>, deleteAfter: Boolean = false): String {
        val transferId = UUID.randomUUID().toString()
        scope.launch {
            val session = engine?.sessionFor(peerId)
            if (session == null || !enabled(session)) {
                notifyOutgoingResult(notificationIds.incrementAndGet(), "Not connected", "The PC is not connected or does not accept files.")
                return@launch
            }
            val files = withContext(Dispatchers.IO) { uris.mapNotNull { uri -> describe(uri)?.let { uri to it } } }
            if (files.isEmpty()) {
                notifyOutgoingResult(notificationIds.incrementAndGet(), "Nothing to send", "The shared items could not be read.")
                return@launch
            }
            val out = Outgoing(peerId, transferId, files, notificationIds.incrementAndGet())
            outgoing[transferId] = out
            try {
                session.send { seq -> Envelope(seq = seq, file_offer = FileOffer(transfer_id = transferId, files = files.map { it.second })) }
                updateOutgoingNotification(out, 0, 0L, "Waiting for ${session.peer?.name} to accept…")
                val accept = withTimeoutOrNull(Protocol.OFFER_TIMEOUT_MS) { out.accept.await() }
                if (accept == null) {
                    runCatching { session.send { seq -> Envelope(seq = seq, transfer_cancel = TransferCancel(ref_id = transferId, index = -1, reason = "timeout")) } }
                    notifyOutgoingResult(out.notificationId, "Not accepted", "${session.peer?.name} did not answer in time.")
                    return@launch
                }
                if (!accept.accepted) {
                    notifyOutgoingResult(out.notificationId, "Declined", "${session.peer?.name} declined the files (${accept.reason}).")
                    return@launch
                }
                var sentBytes = 0L
                val total = files.sumOf { it.second.size }
                var failures = 0
                files.forEachIndexed { index, (uri, meta) ->
                    val before = sentBytes
                    val result = streams.send(
                        peerId, StreamPurpose.STREAM_PURPOSE_FILE, transferId, index, meta.size, meta.name, meta.mime,
                        source = {
                            if (uri.scheme == "file") java.io.FileInputStream(File(uri.path!!))
                            else context.contentResolver.openInputStream(uri) ?: throw IOException("cannot open ${meta.name}")
                        },
                        onProgress = { done ->
                            sentBytes = before + done
                            updateOutgoingNotification(out, index, sentBytes, "${index + 1}/${files.size} · ${if (total > 0) (sentBytes * 100 / total).toInt() else 0}%")
                        },
                    )
                    if (result.isFailure) {
                        failures++
                        TLog.w(TAG, "file ${meta.name} failed: ${result.exceptionOrNull()?.message}")
                        if (result.exceptionOrNull()?.message?.contains("cancelled by peer") == true) {
                            notifyOutgoingResult(out.notificationId, "Cancelled", "${session.peer?.name} cancelled the transfer.")
                            return@launch
                        }
                    }
                    sentBytes = before + meta.size
                }
                notifyOutgoingResult(
                    out.notificationId,
                    if (failures == 0) "Sent to ${session.peer?.name}" else "${files.size - failures} of ${files.size} sent",
                    files.joinToString(", ") { it.second.name },
                )
            } catch (e: IOException) {
                notifyOutgoingResult(out.notificationId, "Transfer failed", e.message ?: "connection lost")
            } finally {
                outgoing.remove(transferId)
                if (deleteAfter) withContext(Dispatchers.IO) { uris.forEach { u -> u.path?.let { File(it) }?.takeIf { u.scheme == "file" }?.delete() } }
            }
        }
        return transferId
    }

    private fun describe(uri: Uri): FileMeta? = try {
        if (uri.scheme == "file") {
            val f = File(uri.path ?: "")
            if (!f.isFile) null
            else FileMeta(name = DownloadSink.sanitise(f.name), size = f.length(), mime = mimeFor(f.name), mtime_ms = f.lastModified())
        } else describeContent(uri)
    } catch (e: Exception) {
        TLog.w(TAG, "cannot describe $uri: ${e.message}")
        null
    }

    private fun mimeFor(name: String): String {
        val ext = name.substringAfterLast('.', "").lowercase()
        return android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
    }

    private fun describeContent(uri: Uri): FileMeta? = try {
        var name = uri.lastPathSegment?.substringAfterLast('/') ?: "file"
        var size = -1L
        var mtime = 0L
        context.contentResolver.query(uri, null, null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                c.getColumnIndex(OpenableColumns.DISPLAY_NAME).takeIf { it >= 0 }?.let { i -> c.getString(i)?.let { name = it } }
                c.getColumnIndex(OpenableColumns.SIZE).takeIf { it >= 0 && !c.isNull(it) }?.let { size = c.getLong(it) }
                c.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED).takeIf { it >= 0 && !c.isNull(it) }?.let { mtime = c.getLong(it) }
            }
        }
        if (size < 0) {
            size = context.contentResolver.openAssetFileDescriptor(uri, "r")?.use { it.length.takeIf { l -> l >= 0 } ?: it.parcelFileDescriptor.statSize } ?: -1L
        }
        if (size < 0) null
        else FileMeta(name = DownloadSink.sanitise(name), size = size, mime = context.contentResolver.getType(uri) ?: "application/octet-stream", mtime_ms = mtime)
    } catch (e: Exception) {
        TLog.w(TAG, "cannot describe $uri: ${e.message}")
        null
    }

    private fun updateOutgoingNotification(out: Outgoing, index: Int, sent: Long, text: String) {
        val total = out.files.sumOf { it.second.size }
        val pct = if (total > 0) (sent * 100 / total).toInt().coerceIn(0, 100) else 0
        val n = NotificationCompat.Builder(context, NotificationChannels.TRANSFERS)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle(if (out.files.size == 1) "Sending ${out.files[0].second.name}" else "Sending ${out.files.size} files")
            .setContentText(text)
            .setProgress(100, pct, false)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .build()
        post(out.notificationId, n)
        if (index < 0) return
    }

    private fun notifyOutgoingResult(id: Int, title: String, text: String) {
        val n = NotificationCompat.Builder(context, NotificationChannels.TRANSFERS)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setAutoCancel(true)
            .build()
        post(id, n)
    }

    private fun post(id: Int, n: android.app.Notification) {
        try {
            nm.notify(id, n)
        } catch (e: SecurityException) {
            TLog.d(TAG, "notification blocked")
        }
    }

    private fun enabled(session: Session) = session.peer?.has("files") == true && session.peer?.has("streams") == true

    companion object {
        private const val TAG = "Files"
        private const val MAX_FILES_PER_OFFER = 200

        fun formatSize(bytes: Long): String = when {
            bytes >= 1_073_741_824 -> "%.1f GB".format(bytes / 1_073_741_824.0)
            bytes >= 1_048_576 -> "%.1f MB".format(bytes / 1_048_576.0)
            bytes >= 1024 -> "%.0f kB".format(bytes / 1024.0)
            else -> "$bytes B"
        }
    }
}

/** Accept / Decline / Cancel actions on the file notifications. */
class FileOfferReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val id = intent.getStringExtra(EXTRA_TRANSFER) ?: return
        when (intent.action) {
            ACTION_ACCEPT -> org.tether.android.AppGraph.files.respond(id, true)
            ACTION_DECLINE -> org.tether.android.AppGraph.files.respond(id, false)
            // Cancelling closes SSL sockets; never do that on the main thread.
            ACTION_CANCEL -> {
                val result = goAsync()
                org.tether.android.AppGraph.scope.launch(Dispatchers.IO) {
                    try {
                        org.tether.android.AppGraph.files.cancelIncoming(id)
                    } finally {
                        result.finish()
                    }
                }
            }
        }
    }

    companion object {
        const val ACTION_ACCEPT = "org.tether.android.action.FILE_ACCEPT"
        const val ACTION_DECLINE = "org.tether.android.action.FILE_DECLINE"
        const val ACTION_CANCEL = "org.tether.android.action.FILE_CANCEL"
        const val EXTRA_TRANSFER = "transfer_id"
    }
}
