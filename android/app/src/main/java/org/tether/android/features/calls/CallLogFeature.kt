// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

import android.content.Context
import android.database.ContentObserver
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.CallLog
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.tether.android.core.Permissions
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Protocol
import org.tether.android.transport.Session
import org.tether.proto.v1.CallLog as CallLogFrame
import org.tether.proto.v1.CallLogChanged
import org.tether.proto.v1.Envelope
import java.io.IOException

/**
 * Call history (docs/reference/protocol.md "Call log"): answers `CallLogRequest` with one `CallLog`
 * page and pushes `CallLogChanged{added}` from a provider observer, at most once per 2 s.
 */
class CallLogFeature(
    private val context: Context,
    private val repo: CallLogRepository,
    private val settings: SettingsRepository,
    private val scope: CoroutineScope,
) : Feature {
    private var engine: EngineContext? = null
    private val observerMutex = Mutex()
    private var observing = false
    @Volatile private var lastId = -1L

    private val throttle = PushThrottle(
        scope, Protocol.CALL_LOG_PUSH_INTERVAL_MS, clock = { SystemClock.elapsedRealtime() },
        onError = { TLog.e(TAG, "call log push failed", it) },
    ) { pushAdded() }

    private val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
        override fun onChange(selfChange: Boolean, uri: Uri?) = throttle.request()
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (enabled(session)) startObserving()
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it !== session && enabled(it) } != false) stopObserving()
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val req = envelope.call_log_request ?: return false
        val requestId = req.request_id.take(64)
        if (!enabled(session)) {
            send(session, CallLogFrame(request_id = requestId))
            return true
        }
        scope.launch {
            val page = try {
                withContext(Dispatchers.IO) { repo.page(req.since_ms, req.before_ms, req.limit) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                TLog.e(TAG, "call log page crashed", e)
                CallLogRepository.Page(emptyList(), false)
            }
            TLog.i(TAG, "sent ${page.entries.size} call log entries (since=${req.since_ms} before=${req.before_ms} more=${page.more}) to ${session.peer?.name}")
            send(session, CallLogFrame(request_id = requestId, entries = page.entries, more = page.more))
        }
        return true
    }

    private suspend fun send(session: Session, frame: CallLogFrame) {
        try {
            session.send { seq -> Envelope(seq = seq, call_log = frame) }
        } catch (e: IOException) {
            TLog.d(TAG, "call log to ${session.peer?.name} failed: ${e.message}")
        }
    }

    private suspend fun startObserving() {
        if (!Permissions.callLog(context)) return
        observerMutex.withLock {
            if (observing) return
            try {
                context.contentResolver.registerContentObserver(CallLog.Calls.CONTENT_URI, true, observer)
                observing = true
            } catch (e: Exception) {
                TLog.w(TAG, "cannot observe the call log", e)
                return
            }
        }
        lastId = withContext(Dispatchers.IO) { repo.maxId() }
        TLog.i(TAG, "observing call log (max id $lastId)")
    }

    private suspend fun stopObserving() {
        observerMutex.withLock {
            if (!observing) return
            runCatching { context.contentResolver.unregisterContentObserver(observer) }
            observing = false
        }
    }

    private suspend fun pushAdded() {
        if (!observing) return
        val since = lastId
        val added = withContext(Dispatchers.IO) { if (since < 0) emptyList() else repo.newerThan(since) }
        if (since < 0) {
            lastId = withContext(Dispatchers.IO) { repo.maxId() }
            return
        }
        if (added.isEmpty()) return
        lastId = maxOf(since, added.maxOf { it.id.toLongOrNull() ?: since })
        val targets = engine?.pairedSessions()?.filter { enabled(it) }.orEmpty()
        for (s in targets) {
            try {
                s.send { seq -> Envelope(seq = seq, call_log_changed = CallLogChanged(added = added)) }
            } catch (e: IOException) {
                TLog.d(TAG, "call log change to ${s.peer?.name} failed: ${e.message}")
            }
        }
        TLog.i(TAG, "pushed ${added.size} new call log entr${if (added.size == 1) "y" else "ies"} to ${targets.size} PC(s)")
    }

    private fun enabled(session: Session): Boolean =
        session.peer?.has("calllog") == true && settings.state.value?.syncCallLog != false && Permissions.callLog(context)

    private companion object {
        const val TAG = "CallLog"
    }
}
