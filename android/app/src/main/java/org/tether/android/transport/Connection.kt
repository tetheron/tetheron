// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.tether.android.core.TLog
import org.tether.proto.v1.Envelope
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.IOException
import java.net.InetSocketAddress
import java.security.cert.X509Certificate
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import javax.net.ssl.SSLSocket

/**
 * One established TLS connection: frames in, frames out, with the per-sender `seq`
 * counter. All socket I/O runs on [Dispatchers.IO]; writes are serialised by a mutex.
 */
class Connection(
    private val socket: SSLSocket,
    /** True if this side dialled the connection (matters for the dedupe rule). */
    val outbound: Boolean,
    val peerFingerprint: String,
    val peerCertificate: X509Certificate,
) {
    private val input = BufferedInputStream(socket.inputStream, 64 * 1024)
    private val output = BufferedOutputStream(socket.outputStream, 64 * 1024)
    private val writeMutex = Mutex()
    private val seq = AtomicLong(0)
    private val closed = AtomicBoolean(false)

    @Volatile var lastSentAt: Long = System.currentTimeMillis(); private set
    @Volatile var lastReceivedAt: Long = System.currentTimeMillis(); private set
    @Volatile var lastSeenSeq: Long = 0L; private set

    val remoteAddress: InetSocketAddress? get() = socket.remoteSocketAddress as? InetSocketAddress
    val isClosed: Boolean get() = closed.get() || socket.isClosed

    /** Read timeout; the session sets this to the keepalive drop interval. */
    fun setReadTimeout(ms: Int) {
        runCatching { socket.soTimeout = ms }
    }

    /** Builds the envelope with the next seq and writes it. */
    suspend fun send(build: (seq: Long) -> Envelope) {
        writeMutex.withLock {
            val env = build(seq.incrementAndGet())
            withContext(Dispatchers.IO) {
                Framing.write(output, env)
            }
            lastSentAt = System.currentTimeMillis()
        }
    }

    /** Reads one frame; null at clean EOF. Throws on timeout or error. */
    suspend fun receive(): Envelope? = withContext(Dispatchers.IO) {
        val env = Framing.read(input) ?: return@withContext null
        lastReceivedAt = System.currentTimeMillis()
        if (lastSeenSeq != 0L && env.seq != lastSeenSeq + 1) {
            TLog.d(TAG, "seq gap from $peerFingerprint: ${lastSeenSeq + 1} -> ${env.seq}")
        }
        lastSeenSeq = env.seq
        env
    }

    fun close() {
        if (closed.compareAndSet(false, true)) {
            try {
                socket.close()
            } catch (_: IOException) {
            }
        }
    }

    private companion object {
        const val TAG = "Conn"
    }
}
