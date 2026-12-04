// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.messages

import android.content.Context
import android.database.ContentObserver
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.Telephony
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.tether.android.core.Permissions
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Protocol
import org.tether.android.transport.Session
import org.tether.android.transport.StreamManager
import org.tether.android.transport.TempFileSink
import org.tether.proto.v1.ConversationList
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.Message
import org.tether.proto.v1.MessageEvent
import org.tether.proto.v1.Messages
import org.tether.proto.v1.SendMessage
import org.tether.proto.v1.SendMessageResult
import org.tether.proto.v1.StreamPurpose
import org.tether.proto.v1.TransferCancel
import java.io.File
import java.io.IOException

/**
 * Messages sync (docs/reference/protocol.md "Messages", ADR-0011). The desktop drives the sync;
 * the phone answers requests, pushes `MessageEvent` from a provider observer, sends SMS
 * (one recipient, no attachments) or MMS (anything else), and serves attachment streams.
 */
class MessagesFeature(
    private val context: Context,
    private val repo: SmsRepository,
    private val smsSender: SmsSender,
    private val mmsSender: MmsSender,
    private val streams: StreamManager,
    private val settings: SettingsRepository,
    private val scope: CoroutineScope,
) : Feature {
    private var engine: EngineContext? = null
    private val observerMutex = Mutex()
    private var observerRegistered = false
    private var snapshot: MessageDiff.Snapshot? = null
    private var debounce: Job? = null
    private val attachmentDir = File(context.cacheDir, "outgoing-mms").apply { mkdirs() }

    private val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
        override fun onChange(selfChange: Boolean, uri: Uri?) {
            scheduleDiff()
        }
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (!enabled(session)) return
        ensureObserver()
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it.peer?.has("messages") == true } == true) stopObserver()
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        when {
            envelope.conversations_request != null -> {
                if (!enabled(session)) return true
                val since = envelope.conversations_request.since_ms
                val threads = withContext(Dispatchers.IO) { repo.conversations(since) }
                TLog.i(TAG, "sent ${threads.size} conversations (since=$since) to ${session.peer?.name}")
                session.send { seq -> Envelope(seq = seq, conversation_list = ConversationList(threads = threads, complete = true)) }
            }
            envelope.messages_request != null -> {
                if (!enabled(session)) return true
                val req = envelope.messages_request
                val limit = if (req.limit <= 0) SmsRepository.MAX_PAGE else req.limit.coerceAtMost(SmsRepository.MAX_PAGE)
                val (list, more) = withContext(Dispatchers.IO) {
                    val threadId = req.thread_id.toLongOrNull()
                    if (req.thread_id.isNotEmpty() && threadId != null) repo.thread(threadId, req.before_ms, limit)
                    else if (req.thread_id.isEmpty()) repo.since(req.since_ms, limit)
                    else emptyList<Message>() to false
                }
                session.send { seq -> Envelope(seq = seq, messages = Messages(request_id = req.request_id, thread_id = req.thread_id, messages = list, more = more)) }
            }
            envelope.send_message != null -> {
                val req = envelope.send_message
                if (!enabled(session)) {
                    reply(session, req.request_id, SendOutcome(false, "messages disabled"))
                    return true
                }
                // The id names temp files and stream keys: refuse anything that is not a plain token.
                if (!Protocol.isValidRefId(req.request_id)) {
                    reply(session, req.request_id.take(64), SendOutcome(false, "invalid request id"))
                    return true
                }
                if (req.attachments.isNotEmpty() && session.peer?.has("streams") != true) {
                    reply(session, req.request_id, SendOutcome(false, "peer does not support streams"))
                    return true
                }
                val peerId = session.peer?.deviceId ?: return true
                scope.launch { handleSend(session, peerId, req) }
            }
            envelope.attachment_request != null -> {
                val req = envelope.attachment_request
                if (!enabled(session) || session.peer?.has("messages.mms") != true) return true
                if (session.peer?.has("streams") != true || !Protocol.isValidRefId(req.request_id)) {
                    TLog.w(TAG, "attachment request ignored (streams=${session.peer?.has("streams")}, id ok=${Protocol.isValidRefId(req.request_id)})")
                    return true
                }
                val peerId = session.peer?.deviceId ?: return true
                scope.launch { serveAttachment(session, peerId, req.request_id, req.part_id) }
            }
            else -> return false
        }
        return true
    }

    // ---- Sending ---------------------------------------------------------------------

    private suspend fun handleSend(session: Session, peerId: String, req: SendMessage) {
        val outcome = try {
            if (req.attachments.isEmpty() && req.addresses.size == 1) {
                smsSender.send(req.request_id, req.addresses[0], req.body, req.sub_id)
            } else {
                sendMms(peerId, req)
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Throwable) {
            // Includes OutOfMemoryError from a huge attachment: the desktop must still get an answer.
            TLog.e(TAG, "send ${req.request_id} crashed", e)
            SendOutcome(false, "error: ${e.javaClass.simpleName}: ${e.message}")
        }
        TLog.i(TAG, "send ${req.request_id}: ok=${outcome.ok} ${outcome.error}")
        reply(session, req.request_id, outcome)
        // The platform stores the sent message itself; diff now so the desktop gets the
        // stored row even if the provider's change notification is late or missing.
        if (outcome.ok) scheduleDiff()
    }

    private suspend fun sendMms(peerId: String, req: SendMessage): SendOutcome {
        if (!Permissions.granted(context, android.Manifest.permission.SEND_SMS)) return SendOutcome(false, "SEND_SMS permission missing")
        val sinks = req.attachments.mapIndexed { index, a ->
            val sink = TempFileSink(attachmentDir, "${req.request_id}-$index")
            streams.expect(peerId, req.request_id, index, a.size, sink, timeoutMs = ATTACHMENT_WAIT_MS)
            sink
        }
        val files = ArrayList<MmsSender.OutgoingPart>()
        try {
            for ((i, sink) in sinks.withIndex()) {
                val file = withTimeoutOrNull(ATTACHMENT_WAIT_MS) { sink.result.await() }
                    ?: run {
                        streams.cancelExpect(peerId, req.request_id, reason = "error:attachment timeout")
                        return SendOutcome(false, "attachment ${i + 1} did not arrive")
                    }
                val meta = req.attachments[i]
                files += MmsSender.OutgoingPart(file, meta.mime.ifBlank { sink.open?.mime.orEmpty() }.ifBlank { "application/octet-stream" }, meta.name.ifBlank { sink.open?.name.orEmpty() })
            }
            return mmsSender.send(req.request_id, req.addresses, req.body, null, req.sub_id, files)
        } catch (e: IOException) {
            return SendOutcome(false, "attachment failed: ${e.message}")
        } finally {
            files.forEach { it.file.delete() }
            sinks.forEach { runCatching { it.result.getCompletedOrNull()?.delete() } }
        }
    }

    private fun <T> kotlinx.coroutines.Deferred<T>.getCompletedOrNull(): T? =
        if (isCompleted && !isCancelled) runCatching { getCompleted() }.getOrNull() else null

    private suspend fun reply(session: Session, requestId: String, outcome: SendOutcome) {
        try {
            session.send { seq ->
                Envelope(seq = seq, send_message_result = SendMessageResult(request_id = requestId, ok = outcome.ok, error = outcome.error, message_id = outcome.messageId))
            }
        } catch (e: IOException) {
            TLog.d(TAG, "cannot deliver send result: ${e.message}")
        }
    }

    // ---- Attachments -----------------------------------------------------------------

    private suspend fun serveAttachment(session: Session, peerId: String, requestId: String, partId: String) {
        val id = partId.toLongOrNull()
        val info = id?.let { withContext(Dispatchers.IO) { repo.partInfo(it) } }
        if (info == null || info.size <= 0) {
            TLog.w(TAG, "attachment $partId not found")
            runCatching { session.send { seq -> Envelope(seq = seq, transfer_cancel = TransferCancel(ref_id = requestId, index = 0, reason = "not_found")) } }
            return
        }
        val result = streams.send(
            peerId, StreamPurpose.STREAM_PURPOSE_ATTACHMENT, requestId, 0, info.size, info.name, info.mime,
            source = { repo.openPart(info.id) ?: throw IOException("part vanished") },
        )
        result.onFailure { e ->
            runCatching { session.send { seq -> Envelope(seq = seq, transfer_cancel = TransferCancel(ref_id = requestId, index = 0, reason = "error:${e.message}")) } }
        }
    }

    // ---- Live events -----------------------------------------------------------------

    private suspend fun ensureObserver() {
        if (!Permissions.granted(context, android.Manifest.permission.READ_SMS)) return
        observerMutex.withLock {
            if (observerRegistered) return
            try {
                // Providers notify on their own authority: Samsung Messages and the platform
                // send notifications to content://sms and content://mms, which are not
                // descendants of content://mms-sms/. Observe all three.
                val cr = context.contentResolver
                cr.registerContentObserver(Telephony.MmsSms.CONTENT_URI, true, observer)
                cr.registerContentObserver(Telephony.Sms.CONTENT_URI, true, observer)
                cr.registerContentObserver(Telephony.Mms.CONTENT_URI, true, observer)
                observerRegistered = true
            } catch (e: Exception) {
                TLog.w(TAG, "cannot observe the SMS provider", e)
                return
            }
        }
        snapshot = withContext(Dispatchers.IO) { repo.snapshot() }
        TLog.i(TAG, "observing SMS/MMS provider (${snapshot?.sms?.size} sms, ${snapshot?.mms?.size} mms)")
    }

    private suspend fun stopObserver() {
        observerMutex.withLock {
            if (!observerRegistered) return
            runCatching { context.contentResolver.unregisterContentObserver(observer) }
            observerRegistered = false
            snapshot = null
        }
    }

    private fun scheduleDiff() {
        synchronized(this) {
            debounce?.cancel()
            debounce = scope.launch {
                delay(DEBOUNCE_MS)
                pushChanges()
            }
        }
    }

    private suspend fun pushChanges() {
        val targets = engine?.pairedSessions()?.filter { enabled(it) }.orEmpty()
        val old = snapshot ?: return
        val new = withContext(Dispatchers.IO) { repo.snapshot() }
        snapshot = new
        if (targets.isEmpty()) return
        val changes = MessageDiff.diff(old, new)
        if (changes.isEmpty()) return
        TLog.d(TAG, "${changes.size} message change(s)")
        for (change in changes.take(MAX_EVENTS_PER_BURST)) {
            val event = when (change) {
                is MessageDiff.Change.Deleted -> MessageEvent(message = Message(id = change.id), deleted = true)
                is MessageDiff.Change.Upsert -> {
                    val m = withContext(Dispatchers.IO) { if (change.mms) repo.mms(change.rawId) else repo.sms(change.rawId) } ?: continue
                    MessageEvent(message = m)
                }
            }
            for (s in targets) {
                try {
                    s.send { seq -> Envelope(seq = seq, message_event = event) }
                } catch (e: IOException) {
                    TLog.d(TAG, "event to ${s.peer?.name} failed: ${e.message}")
                }
            }
        }
    }

    private fun enabled(session: Session): Boolean =
        session.peer?.has("messages") == true && settings.state.value?.syncMessages != false && Permissions.messages(context)

    private companion object {
        const val TAG = "Messages"
        const val DEBOUNCE_MS = 300L
        const val ATTACHMENT_WAIT_MS = 60_000L
        const val MAX_EVENTS_PER_BURST = 100
    }
}
