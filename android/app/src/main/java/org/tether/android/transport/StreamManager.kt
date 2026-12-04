// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import org.tether.android.core.TLog
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.StreamOpen
import org.tether.proto.v1.StreamPurpose
import org.tether.proto.v1.TransferCancel
import org.tether.proto.v1.TransferProgress
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.util.concurrent.ConcurrentHashMap

/** Identifies one stream: docs/reference/protocol.md maps `(peer, ref_id, index)` to a pending transfer. */
data class StreamKey(val peerId: String, val refId: String, val index: Int)

/**
 * Where the bytes of an inbound stream go. All methods run on [Dispatchers.IO].
 * Implementations write to a temporary location and finish/rename in [complete];
 * [fail] must discard partial data.
 */
interface StreamSink {
    /** Called once the stream is bound; returns the output that receives exactly `open.size` bytes. */
    fun open(open: StreamOpen): OutputStream

    /** Bytes written so far; called at most every 500 ms. */
    fun progress(bytes: Long, total: Long) {}

    /** All bytes written and the output closed. */
    fun complete()

    /** Cancelled, truncated or failed; partial data must be removed. */
    fun fail(reason: String)
}

/** UI-facing progress of our own outbound streams, mirrored from the peer's `TransferProgress`. */
data class RemoteProgress(val peerId: String, val refId: String, val index: Int, val bytes: Long)

/**
 * Secondary stream connections (docs/reference/protocol.md "Secondary streams", ADR-0014).
 *
 * Inbound: the engine hands over a freshly accepted TLS connection whose first frame was
 * `StreamOpen`; the manager binds it to a sink a feature registered with [expect], or
 * parks it for up to 10 s when the control frame has not arrived yet. Outbound: [send]
 * dials the peer, writes the `StreamOpen` frame and streams the bytes. At most
 * [Protocol.STREAMS_PER_PEER] streams per peer in either direction; `TransferProgress`
 * at most every 500 ms; `TransferCancel` in both directions.
 */
class StreamManager(
    private val scope: CoroutineScope,
    private val engine: () -> EngineContext?,
    /** Opens a verified TLS connection to the peer's stream port. */
    private val dialer: suspend (peerId: String) -> Connection,
    /** How long an unmatched inbound stream is parked (10 s per docs/reference/protocol.md; shorter in tests). */
    private val orphanHoldMs: Long = Protocol.STREAM_ORPHAN_HOLD_MS,
) {
    private class Pending(val expectedSize: Long, val sink: StreamSink, val timeout: Job)
    private class Orphan(val connection: Connection, val open: StreamOpen, val timeout: Job)
    private class Active(@Volatile var connection: Connection?) {
        @Volatile var job: Job? = null
        @Volatile var cancelReason: String? = null
        @Volatile var lastActivity: Long = System.currentTimeMillis()
        fun touch() { lastActivity = System.currentTimeMillis() }

        /** Marks the stream cancelled and closes whatever connection it has (now or after dialling). */
        fun abort(reason: String) {
            cancelReason = reason
            connection?.close()
            job?.cancel()
        }
    }

    private val pending = ConcurrentHashMap<StreamKey, Pending>()
    private val orphans = ConcurrentHashMap<StreamKey, Orphan>()
    private val active = ConcurrentHashMap<StreamKey, Active>()
    private val permits = ConcurrentHashMap<String, Semaphore>()
    private val lock = Any()

    private val _remoteProgress = MutableSharedFlow<RemoteProgress>(extraBufferCapacity = 64)
    val remoteProgress: SharedFlow<RemoteProgress> = _remoteProgress.asSharedFlow()

    // ---- Inbound ---------------------------------------------------------------------

    /**
     * Registers a sink for a stream the peer will (or already did) open. [expectedSize] is
     * the size from the control frame; -1 if the control frame carries none. The
     * registration lapses after [timeoutMs] with `sink.fail("timeout")`.
     */
    fun expect(peerId: String, refId: String, index: Int, expectedSize: Long, sink: StreamSink, timeoutMs: Long = DEFAULT_EXPECT_TIMEOUT_MS) {
        val key = StreamKey(peerId, refId, index)
        val orphan: Orphan?
        synchronized(lock) {
            orphan = orphans.remove(key)
            if (orphan == null) {
                pending.remove(key)?.timeout?.cancel()
                val timeout = scope.launch {
                    delay(timeoutMs)
                    val p = synchronized(lock) { pending.remove(key) } ?: return@launch
                    TLog.w(TAG, "no stream arrived for $key within ${timeoutMs}ms")
                    withContext(Dispatchers.IO) { runCatching { p.sink.fail("timeout") } }
                }
                pending[key] = Pending(expectedSize, sink, timeout)
            }
        }
        if (orphan != null) {
            orphan.timeout.cancel()
            start(key, orphan.connection, orphan.open, expectedSize, sink)
        }
    }

    /** Drops a registration made with [expect]; aborts the stream if it is already running. */
    fun cancelExpect(peerId: String, refId: String, index: Int? = null, reason: String = "user") {
        cancelLocal(peerId, refId, index, reason, notifyPeer = true)
    }

    /** Engine entry point: an accepted connection whose first frame was [open]. Peer is paired. */
    fun onInbound(peerId: String, open: StreamOpen, connection: Connection) {
        val key = StreamKey(peerId, open.ref_id, open.index)
        if (open.ref_id.isEmpty() || open.size < 0) {
            TLog.w(TAG, "rejecting malformed StreamOpen from ${peerId.take(8)}")
            connection.close()
            return
        }
        val p: Pending?
        synchronized(lock) {
            p = pending.remove(key)
            if (p == null) {
                // Control frame not here yet: park the stream for up to 10 s.
                orphans.remove(key)?.let { it.timeout.cancel(); it.connection.close() }
                val perPeer = orphans.keys.count { it.peerId == peerId }
                if (perPeer >= MAX_ORPHANS_PER_PEER) {
                    TLog.w(TAG, "too many unbound streams from ${peerId.take(8)}; closing $key")
                    connection.close()
                    return
                }
                val timeout = scope.launch {
                    delay(orphanHoldMs)
                    val o = synchronized(lock) { orphans.remove(key) } ?: return@launch
                    TLog.w(TAG, "no request matched stream $key within ${orphanHoldMs}ms; closing")
                    o.connection.close()
                }
                orphans[key] = Orphan(connection, open, timeout)
                TLog.d(TAG, "holding unbound stream $key (${open.size} bytes)")
            }
        }
        if (p != null) {
            p.timeout.cancel()
            start(key, connection, open, p.expectedSize, p.sink)
        }
    }

    private fun start(key: StreamKey, connection: Connection, open: StreamOpen, expectedSize: Long, sink: StreamSink) {
        val entry = Active(connection)
        active[key] = entry
        entry.job = scope.launch(Dispatchers.IO) {
            var reason: String? = null
            var watchdog: Job? = null
            try {
                if (expectedSize >= 0 && open.size > expectedSize) {
                    reason = "error:size exceeds announced ${expectedSize}"
                    return@launch
                }
                permitFor(key.peerId).withPermit {
                    if (entry.cancelReason != null) throw IOException(entry.cancelReason)
                    TLog.i(TAG, "receiving ${open.purpose} $key ${open.size} bytes")
                    connection.setReadTimeout(STREAM_READ_TIMEOUT_MS)
                    entry.touch()
                    watchdog = watchdog(entry)
                    val out = sink.open(open)
                    try {
                        copyExactly(connection.rawInput, out, open.size, onProgress = { done ->
                            sink.progress(done, open.size)
                            sendControl(key.peerId) { seq ->
                                Envelope(seq = seq, transfer_progress = TransferProgress(ref_id = key.refId, index = key.index, bytes = done))
                            }
                        }, onChunk = entry::touch)
                        out.flush()
                    } finally {
                        runCatching { out.close() }
                    }
                }
            } catch (e: CancellationException) {
                reason = entry.cancelReason ?: "cancelled"
            } catch (e: EOFException) {
                reason = entry.cancelReason ?: "error:truncated"
            } catch (e: IOException) {
                reason = entry.cancelReason ?: "error:${e.message}"
            } catch (e: Exception) {
                TLog.e(TAG, "stream $key failed", e)
                reason = "error:${e.message}"
            } finally {
                watchdog?.cancel()
                active.remove(key, entry)
                connection.close()
                if (reason == null) {
                    TLog.i(TAG, "stream $key complete")
                    runCatching { sink.complete() }.onFailure { TLog.e(TAG, "sink completion failed", it) }
                } else {
                    TLog.w(TAG, "stream $key aborted: $reason")
                    runCatching { sink.fail(reason) }
                    if (entry.cancelReason == null) {
                        // Our side gave up; tell the peer why (docs/reference/protocol.md "Cancellation").
                        sendControl(key.peerId) { seq ->
                            Envelope(seq = seq, transfer_cancel = TransferCancel(ref_id = key.refId, index = key.index, reason = reason))
                        }
                    }
                }
            }
        }
    }

    // ---- Outbound --------------------------------------------------------------------

    /**
     * Dials the peer and streams [size] bytes from [source] under `StreamOpen{purpose, refId,
     * index, size, name, mime}`. Suspends until the peer has read everything (or failed).
     * Queues behind other streams to the same peer beyond the per-peer limit.
     */
    suspend fun send(
        peerId: String,
        purpose: StreamPurpose,
        refId: String,
        index: Int,
        size: Long,
        name: String = "",
        mime: String = "",
        source: () -> InputStream,
        onProgress: ((Long) -> Unit)? = null,
    ): Result<Unit> = withContext(Dispatchers.IO) {
        val key = StreamKey(peerId, refId, index)
        // Registered before dialling so a TransferCancel that lands during the TLS handshake still takes effect.
        val entry = Active(null)
        active[key] = entry
        permitFor(peerId).withPermit {
            var watchdog: Job? = null
            try {
                if (entry.cancelReason != null) throw IOException(entry.cancelReason)
                val conn = dialer(peerId)
                entry.connection = conn
                if (entry.cancelReason != null) throw IOException(entry.cancelReason)
                entry.touch()
                watchdog = watchdog(entry)
                TLog.i(TAG, "sending $purpose $key $size bytes")
                conn.send { seq ->
                    Envelope(seq = seq, stream_open = StreamOpen(purpose = purpose, ref_id = refId, index = index, size = size, name = name, mime = mime))
                }
                source().use { input ->
                    copyExactly(input, conn.rawOutput, size, onProgress = { done -> onProgress?.invoke(done) }, onChunk = entry::touch)
                }
                conn.rawOutput.flush()
                conn.shutdownOutput()
                // Wait for the peer to finish reading and close; keeps our FIN/close_notify after the data.
                conn.setReadTimeout(STREAM_DRAIN_TIMEOUT_MS)
                runCatching { conn.rawInput.read() }
                TLog.i(TAG, "stream $key sent")
                Result.success(Unit)
            } catch (e: CancellationException) {
                throw e
            } catch (e: IOException) {
                val why = entry.cancelReason ?: e.message ?: "io"
                TLog.w(TAG, "stream $key send failed: $why")
                Result.failure(IOException(why, e))
            } catch (e: Exception) {
                TLog.e(TAG, "stream $key send crashed", e)
                Result.failure(e)
            } finally {
                watchdog?.cancel()
                active.remove(key, entry)
                entry.connection?.close()
            }
        }
    }

    /** Closes a stream that made no progress for [STALL_MS]; SO_TIMEOUT does not cover blocked writes. */
    private fun watchdog(entry: Active): Job = scope.launch {
        while (true) {
            delay(STALL_CHECK_MS)
            if (System.currentTimeMillis() - entry.lastActivity > STALL_MS) {
                TLog.w(TAG, "stream stalled for ${STALL_MS}ms; closing")
                entry.abort("error:stalled")
                return@launch
            }
        }
    }

    /** Service stopping: drop every stream without telling peers (the control connections go too). */
    fun cancelAll() {
        val failedSinks = ArrayList<StreamSink>()
        synchronized(lock) {
            pending.values.forEach { it.timeout.cancel(); failedSinks += it.sink }
            pending.clear()
            orphans.values.forEach { it.timeout.cancel(); it.connection.close() }
            orphans.clear()
        }
        active.values.toList().forEach { it.abort("shutdown") }
        active.clear()
        if (failedSinks.isNotEmpty()) scope.launch(Dispatchers.IO) { failedSinks.forEach { runCatching { it.fail("shutdown") } } }
    }

    // ---- Control frames --------------------------------------------------------------

    /** `TransferCancel` from the peer: abort whatever we have under that id. */
    fun onTransferCancel(peerId: String, cancel: TransferCancel) {
        // uint32 0xFFFFFFFF arrives as Int -1 through Wire.
        val index = if (cancel.index == -1) null else cancel.index
        cancelLocal(peerId, cancel.ref_id, index, "cancelled by peer: ${cancel.reason}", notifyPeer = false)
    }

    /** `TransferProgress` from the peer about one of our outbound streams. */
    fun onTransferProgress(peerId: String, progress: TransferProgress) {
        _remoteProgress.tryEmit(RemoteProgress(peerId, progress.ref_id, progress.index, progress.bytes))
    }

    /** Aborts our side of a transfer and tells the peer. */
    fun cancel(peerId: String, refId: String, index: Int?, reason: String = "user") {
        cancelLocal(peerId, refId, index, reason, notifyPeer = true)
    }

    /** True while any stream for [refId] is pending, parked or running. */
    fun isActive(peerId: String, refId: String): Boolean {
        fun Map<StreamKey, *>.hit() = keys.any { it.peerId == peerId && it.refId == refId }
        return pending.hit() || orphans.hit() || active.hit()
    }

    private fun cancelLocal(peerId: String, refId: String, index: Int?, reason: String, notifyPeer: Boolean) {
        fun matches(k: StreamKey) = k.peerId == peerId && k.refId == refId && (index == null || k.index == index)
        val failedSinks = ArrayList<StreamSink>()
        synchronized(lock) {
            pending.keys.filter(::matches).forEach { k -> pending.remove(k)?.let { it.timeout.cancel(); failedSinks += it.sink } }
            orphans.keys.filter(::matches).forEach { k -> orphans.remove(k)?.let { it.timeout.cancel(); it.connection.close() } }
        }
        active.keys.filter(::matches).forEach { k -> active[k]?.abort(reason) }
        if (failedSinks.isNotEmpty()) {
            scope.launch(Dispatchers.IO) { failedSinks.forEach { runCatching { it.fail(reason) } } }
        }
        if (notifyPeer) {
            val wireIndex = index ?: Protocol.CANCEL_WHOLE_TRANSFER.toInt()
            sendControl(peerId) { seq -> Envelope(seq = seq, transfer_cancel = TransferCancel(ref_id = refId, index = wireIndex, reason = reason)) }
        }
    }

    private fun sendControl(peerId: String, build: (Long) -> Envelope) {
        val session = engine()?.sessionFor(peerId) ?: return
        if (session.peer?.has("streams") != true) return
        scope.launch {
            try {
                session.send(build)
            } catch (e: IOException) {
                TLog.d(TAG, "control frame to ${peerId.take(8)} failed: ${e.message}")
            }
        }
    }

    private fun permitFor(peerId: String): Semaphore = permits.getOrPut(peerId) { Semaphore(Protocol.STREAMS_PER_PEER) }

    companion object {
        private const val TAG = "Streams"
        private const val MAX_ORPHANS_PER_PEER = 8
        private const val DEFAULT_EXPECT_TIMEOUT_MS = 60_000L
        private const val STREAM_READ_TIMEOUT_MS = 30_000
        private const val STREAM_DRAIN_TIMEOUT_MS = 10_000
        private const val STALL_MS = 30_000L
        private const val STALL_CHECK_MS = 5_000L
        private const val BUFFER = 64 * 1024

        /**
         * Copies exactly [size] bytes, reporting cumulative progress through [onProgress] at
         * most every [Protocol.PROGRESS_INTERVAL_MS] and once at the end. Throws
         * [EOFException] if the input ends early.
         */
        fun copyExactly(input: InputStream, out: OutputStream, size: Long, onProgress: ((Long) -> Unit)? = null, onChunk: (() -> Unit)? = null) {
            val buf = ByteArray(BUFFER)
            var done = 0L
            var lastReport = System.currentTimeMillis()
            while (done < size) {
                val want = minOf(buf.size.toLong(), size - done).toInt()
                val n = input.read(buf, 0, want)
                if (n < 0) throw EOFException("stream ended after $done of $size bytes")
                out.write(buf, 0, n)
                done += n
                onChunk?.invoke()
                val now = System.currentTimeMillis()
                if (onProgress != null && (now - lastReport >= Protocol.PROGRESS_INTERVAL_MS || done == size)) {
                    lastReport = now
                    onProgress(done)
                }
            }
        }
    }
}
