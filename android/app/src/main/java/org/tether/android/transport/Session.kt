// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.tether.android.core.TLog
import org.tether.android.core.TrustedDesktop
import org.tether.android.pairing.PairingLink
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.Hello
import org.tether.proto.v1.Ping
import org.tether.proto.v1.Pong
import org.tether.proto.v1.Unpair
import java.io.IOException
import java.net.SocketTimeoutException
import java.util.concurrent.atomic.AtomicBoolean

sealed interface SessionState {
    /** TLS done, Hello not yet exchanged. */
    data object Handshaking : SessionState

    /** Hello exchanged; peer is not trusted. Only Hello/Ping/Pong/Pair* allowed. */
    data class Unpaired(val peer: PeerInfo) : SessionState

    /** Hello exchanged with a trusted desktop. Features are active. */
    data class Paired(val peer: PeerInfo, val trusted: TrustedDesktop) : SessionState

    data class Closed(val reason: String, val peer: PeerInfo?) : SessionState
}

/** Callbacks the connection manager / features implement. All invoked on the session scope. */
interface SessionHandler {
    /**
     * Called once the peer's Hello has been validated. Return false to have the session
     * closed quietly (the dedupe rule); return true to continue.
     */
    suspend fun onHello(session: Session): Boolean

    /** Session became paired: either trusted at Hello time or just finished pairing. */
    suspend fun onPaired(session: Session)

    /** Any non-keepalive frame after Hello. Unpaired restrictions are already enforced. */
    suspend fun onMessage(session: Session, envelope: Envelope)

    suspend fun onClosed(session: Session, reason: String)
}

/**
 * State machine for one connection (docs/reference/protocol.md "Transport" + "Session flow").
 * Hello both ways, `device_id == fingerprint`, `protocol_version == 1`, unpaired
 * restrictions, Ping every 15 s when idle, drop after 45 s of silence (implemented as
 * the socket read timeout).
 */
class Session(
    val connection: Connection,
    private val local: LocalInfo,
    private val lookupTrusted: (String) -> TrustedDesktop?,
    parentScope: CoroutineScope,
    private val handler: SessionHandler,
    /**
     * A frame the engine already read from an inbound connection to tell control
     * connections (Hello) from secondary streams (StreamOpen). Consumed as the peer's Hello.
     */
    private val firstFrame: Envelope? = null,
) : PairingLink {
    val peerFingerprint: String get() = connection.peerFingerprint
    val outbound: Boolean get() = connection.outbound

    private val _state = MutableStateFlow<SessionState>(SessionState.Handshaking)
    val state: StateFlow<SessionState> = _state.asStateFlow()

    @Volatile override var peer: PeerInfo? = null; private set
    val isPaired: Boolean get() = _state.value is SessionState.Paired
    val trusted: TrustedDesktop? get() = (_state.value as? SessionState.Paired)?.trusted

    override val remoteHost: String? get() = connection.remoteAddress?.address?.hostAddress
    override val remoteEndpoint: String?
        get() = connection.remoteAddress?.let { "${it.address?.hostAddress ?: it.hostString}:${it.port}" }
    override val peerCertificateDer: ByteArray? get() = connection.peerCertificate?.encoded

    private val scope = CoroutineScope(parentScope.coroutineContext + SupervisorJob(parentScope.coroutineContext[Job]))
    private val closing = AtomicBoolean(false)
    private val unpairNotified = AtomicBoolean(false)
    private var quiet = false

    fun start(): Job = scope.launch { run() }

    private suspend fun run() {
        var reason = "closed"
        try {
            sendHello()
            connection.setReadTimeout(Protocol.HELLO_TIMEOUT_MS)
            val first = firstFrame ?: connection.receive() ?: throw IOException("peer closed before Hello")
            val hello = first.hello ?: throw ProtocolViolation("first frame was not Hello")
            validateHello(hello)
            val info = PeerInfo(
                deviceId = hello.device_id,
                name = Protocol.cleanName(hello.name).ifBlank { hello.device_id.take(8) },
                kind = hello.kind,
                capabilities = hello.capabilities.toSet(),
                appVersion = hello.app_version,
            )
            peer = info
            val trustedRecord = lookupTrusted(info.deviceId)
            TLog.i(TAG, "hello from ${info.name} (${info.deviceId.take(8)}…) paired=${trustedRecord != null} outbound=$outbound")

            // Register with the engine first so observers of [state] never see a live
            // session that the engine does not know about yet (dedupe / reconnect rely on it).
            if (!handler.onHello(this)) {
                quiet = true
                reason = "superseded"
                return
            }
            if (trustedRecord != null) allowTrustedFrames()
            _state.value = if (trustedRecord != null) SessionState.Paired(info, trustedRecord) else SessionState.Unpaired(info)
            connection.setReadTimeout(Protocol.DEAD_AFTER_MS)
            scope.launch { keepalive() }
            if (trustedRecord != null) handler.onPaired(this)

            while (scope.isActive) {
                val env = connection.receive() ?: run { reason = "peer closed"; return }
                dispatch(env)
            }
        } catch (e: CancellationException) {
            reason = "cancelled"
            throw e
        } catch (e: SocketTimeoutException) {
            reason = if (peer == null) "hello timeout" else "keepalive timeout"
            TLog.w(TAG, "$reason for ${peer?.name ?: peerFingerprint.take(8)}")
        } catch (e: ProtocolViolation) {
            reason = "protocol: ${e.message}"
            TLog.w(TAG, reason)
        } catch (e: IOException) {
            reason = "io: ${e.message}"
            TLog.d(TAG, "connection to ${peer?.name ?: peerFingerprint.take(8)} ended: ${e.message}")
        } catch (e: Exception) {
            reason = "error: ${e.message}"
            TLog.e(TAG, "session failure", e)
        } finally {
            finish(reason)
        }
    }

    private suspend fun sendHello() {
        connection.send { seq ->
            Envelope(
                seq = seq,
                hello = Hello(
                    device_id = local.deviceId,
                    name = local.name,
                    kind = local.kind,
                    protocol_version = Protocol.VERSION,
                    capabilities = local.capabilities,
                    app_version = local.appVersion,
                ),
            )
        }
    }

    private fun validateHello(hello: Hello) {
        if (hello.protocol_version != Protocol.VERSION) {
            throw ProtocolViolation("unsupported protocol_version ${hello.protocol_version}")
        }
        if (hello.device_id != connection.peerFingerprint) {
            throw ProtocolViolation("Hello.device_id does not match certificate fingerprint")
        }
    }

    private suspend fun dispatch(env: Envelope) {
        when {
            env.ping != null -> send { seq -> Envelope(seq = seq, pong = Pong(ts_ms = env.ping.ts_ms)) }
            env.pong != null -> Unit
            env.hello != null -> throw ProtocolViolation("duplicate Hello")
            else -> {
                if (!isPaired && !Protocol.isAllowedUnpaired(env)) {
                    // The peer still believes we are paired (it kept its record while we were
                    // offline). Tell it once and ignore the frame instead of closing and churning.
                    if (unpairNotified.compareAndSet(false, true)) {
                        TLog.i(TAG, "unpaired peer ${peer?.name} sent a restricted message; replying Unpair")
                        send { seq -> Envelope(seq = seq, unpair = Unpair()) }
                    }
                    return
                }
                handler.onMessage(this, env)
            }
        }
    }

    private suspend fun keepalive() {
        while (scope.isActive && !connection.isClosed) {
            val idleFor = System.currentTimeMillis() - connection.lastSentAt
            val wait = Protocol.PING_IDLE_MS - idleFor
            if (wait > 0) {
                delay(wait)
                continue
            }
            try {
                send { seq -> Envelope(seq = seq, ping = Ping(ts_ms = System.currentTimeMillis())) }
            } catch (e: IOException) {
                close("ping failed: ${e.message}")
                return
            }
        }
    }

    /** Sends a frame; the builder receives the next seq. Throws [IOException] if the socket is gone. */
    override suspend fun send(build: (seq: Long) -> Envelope) {
        if (connection.isClosed) throw IOException("connection closed")
        connection.send(build)
    }

    /** Upgrades an unpaired session after a successful pairing. */
    override suspend fun markPaired(record: TrustedDesktop) {
        val info = peer ?: return
        if (_state.value is SessionState.Paired) return
        allowTrustedFrames()
        _state.value = SessionState.Paired(info, record)
        handler.onPaired(this)
    }

    /** The peer is trusted from here on: frames up to 4 MiB (docs/reference/protocol.md "Limits before pairing"). */
    override fun allowTrustedFrames() {
        connection.maxFrameBytes = Protocol.MAX_FRAME_TRUSTED
    }

    override fun closeLink(reason: String) = close(reason)

    /** Closes the connection; the run loop then reports [reason] to the handler. */
    fun close(reason: String = "closed by app", quietly: Boolean = false) {
        if (quietly) quiet = true
        connection.close()
        scope.launch { finish(reason) }
    }

    /** Suspends until the Hello exchange has completed or the session died. */
    suspend fun awaitHello(): SessionState = state.first { it !is SessionState.Handshaking }

    private suspend fun finish(reason: String) {
        if (!closing.compareAndSet(false, true)) return
        connection.close()
        _state.value = SessionState.Closed(reason, peer)
        try {
            if (!quiet) handler.onClosed(this, reason) else handler.onClosed(this, "superseded")
        } finally {
            scope.cancel()
        }
    }

    class ProtocolViolation(message: String) : IOException(message)

    private companion object {
        const val TAG = "Session"
    }
}
