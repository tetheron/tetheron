// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.tether.android.core.TLog
import org.tether.proto.v1.Envelope
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetSocketAddress
import java.security.cert.X509Certificate
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import javax.net.ssl.SSLSocket

/** The byte pipe under a [Connection]; an [SSLSocket] in production, piped streams in tests. */
interface ByteTransport {
    val input: InputStream
    val output: OutputStream
    val remoteAddress: InetSocketAddress?
    val isClosed: Boolean
    fun setReadTimeout(ms: Int)

    /** Half-close our side if the transport supports it; errors are swallowed by the caller. */
    fun shutdownOutput()
    fun close()
}

class SocketTransport(private val socket: SSLSocket) : ByteTransport {
    override val input: InputStream = socket.inputStream
    override val output: OutputStream = socket.outputStream
    override val remoteAddress: InetSocketAddress? get() = socket.remoteSocketAddress as? InetSocketAddress
    override val isClosed: Boolean get() = socket.isClosed
    override fun setReadTimeout(ms: Int) {
        socket.soTimeout = ms
    }

    override fun shutdownOutput() = socket.shutdownOutput()
    override fun close() = socket.close()
}

/**
 * One established TLS connection: frames in, frames out, with the per-sender `seq`
 * counter. All socket I/O runs on [Dispatchers.IO]; writes are serialised by a mutex.
 */
class Connection(
    private val transport: ByteTransport,
    /** True if this side dialled the connection (matters for the dedupe rule). */
    val outbound: Boolean,
    val peerFingerprint: String,
    /** Null only for test transports; TLS connections always carry the peer's leaf certificate. */
    val peerCertificate: X509Certificate?,
) {
    constructor(socket: SSLSocket, outbound: Boolean, peerFingerprint: String, peerCertificate: X509Certificate) :
        this(SocketTransport(socket), outbound, peerFingerprint, peerCertificate)

    private val input = BufferedInputStream(transport.input, 64 * 1024)
    private val output = BufferedOutputStream(transport.output, 64 * 1024)
    private val writeMutex = Mutex()
    private val seq = AtomicLong(0)
    private val closed = AtomicBoolean(false)

    @Volatile var lastSentAt: Long = System.currentTimeMillis(); private set
    @Volatile var lastReceivedAt: Long = System.currentTimeMillis(); private set
    @Volatile var lastSeenSeq: Long = 0L; private set

    /**
     * Largest frame accepted from the peer. Starts at the limit for peers that are not
     * trusted; the engine / session raise it once the peer's certificate is found in the
     * trust store or pairing completed (docs/reference/protocol.md "Limits before pairing").
     */
    @Volatile var maxFrameBytes: Int = Protocol.MAX_FRAME_UNTRUSTED

    val remoteAddress: InetSocketAddress? get() = transport.remoteAddress
    val isClosed: Boolean get() = closed.get() || transport.isClosed

    /**
     * The buffered byte streams behind the framing, for secondary stream connections
     * (docs/reference/protocol.md "Secondary streams"): after the single `StreamOpen` frame the
     * raw payload follows on the same connection. Never mix with [send]/[receive].
     */
    val rawInput: InputStream get() = input
    val rawOutput: OutputStream get() = output

    /** Half-closes our side when the transport supports it (Conscrypt may not); errors are ignored. */
    fun shutdownOutput() {
        try {
            output.flush()
            transport.shutdownOutput()
        } catch (_: Exception) {
        }
    }

    /** Read timeout; the session sets this to the keepalive drop interval. */
    fun setReadTimeout(ms: Int) {
        runCatching { transport.setReadTimeout(ms) }
    }

    /**
     * Builds the envelope with the next seq and writes it. A write that does not complete
     * within [SEND_TIMEOUT_MS] (stalled peer, full socket buffer) closes the connection and
     * throws, so keepalive and unpair never hang on the write mutex.
     */
    suspend fun send(build: (seq: Long) -> Envelope) {
        writeMutex.withLock {
            val env = build(seq.incrementAndGet())
            val ok = withTimeoutOrNull(SEND_TIMEOUT_MS) {
                withContext(Dispatchers.IO) {
                    Framing.write(output, env)
                }
            }
            if (ok == null) {
                TLog.w(TAG, "send to ${peerFingerprint.take(8)} stalled for ${SEND_TIMEOUT_MS}ms; closing")
                close()
                throw IOException("send timed out")
            }
            lastSentAt = System.currentTimeMillis()
        }
    }

    /** Reads one frame; null at clean EOF. Throws on timeout or error. */
    suspend fun receive(): Envelope? = withContext(Dispatchers.IO) {
        val env = Framing.read(input, maxFrameBytes) ?: return@withContext null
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
                transport.close()
            } catch (_: IOException) {
            }
        }
    }

    private companion object {
        const val TAG = "Conn"
        const val SEND_TIMEOUT_MS = 15_000L
    }
}
