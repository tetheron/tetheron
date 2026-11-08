// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.core.TrustedDesktopStore
import org.tether.android.core.identity.Identity
import org.tether.android.discovery.DiscoveryRepository
import org.tether.android.pairing.HostPort
import org.tether.android.pairing.PairingManager
import org.tether.android.transport.tls.TlsContextFactory
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.Unpair
import java.io.IOException
import java.net.InetSocketAddress
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLSocket

/**
 * Owns the listening socket, all sessions, the dedupe rule and the reconnect loop.
 * Lives for the process; [start]/[stop] are driven by the foreground service.
 */
class TetherEngine(
    private val identityDeferred: Deferred<Identity>,
    private val settings: SettingsRepository,
    private val trust: TrustedDesktopStore,
    private val discovery: DiscoveryRepository,
    private val pairing: PairingManager,
    private val features: List<Feature>,
    private val appVersion: String,
    parentScope: CoroutineScope,
) : SessionHandler, EngineContext {

    private val scope = CoroutineScope(parentScope.coroutineContext + SupervisorJob(parentScope.coroutineContext[Job]))
    private var runJob: Job? = null
    private var server: SSLServerSocket? = null
    private lateinit var tls: TlsContextFactory
    private lateinit var identity: Identity

    private val _running = MutableStateFlow(false)
    val running: StateFlow<Boolean> = _running.asStateFlow()

    private val _listening = MutableStateFlow(false)
    val listening: StateFlow<Boolean> = _listening.asStateFlow()

    /** Sessions that completed Hello, by peer id. Includes unpaired ones. */
    private val _sessions = MutableStateFlow<Map<String, Session>>(emptyMap())
    val sessions: StateFlow<Map<String, Session>> = _sessions.asStateFlow()

    /** Desktop ids currently being dialled by the reconnect loop or the UI. */
    private val _dialing = MutableStateFlow<Set<String>>(emptySet())
    val dialing: StateFlow<Set<String>> = _dialing.asStateFlow()

    /** Desktops the user explicitly disconnected; auto-reconnect skips them. */
    private val suppressed = MutableStateFlow<Set<String>>(emptySet())
    private val kick = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    private val sessionsMutex = Mutex()
    private val dialers = HashMap<String, Job>()

    val deviceId: String? get() = if (::identity.isInitialized) identity.deviceId else null

    init {
        features.forEach { it.attach(this) }
    }

    @Synchronized
    fun start() {
        if (runJob?.isActive == true) return
        runJob = scope.launch {
            try {
                identity = identityDeferred.await()
                tls = TlsContextFactory(identity)
                trust.awaitLoaded()
                _running.value = true
                launch { acceptLoop() }
                launch { reconnectSupervisor() }
            } catch (e: Exception) {
                TLog.e(TAG, "engine failed to start", e)
                _running.value = false
            }
        }
    }

    @Synchronized
    fun stop() {
        val job = runJob ?: return
        runJob = null
        _running.value = false
        runCatching { server?.close() }
        server = null
        _listening.value = false
        synchronized(dialers) {
            dialers.values.forEach { it.cancel() }
            dialers.clear()
        }
        _sessions.value.values.forEach { it.close("service stopped") }
        _sessions.value = emptyMap()
        _dialing.value = emptySet()
        job.cancel()
    }

    /** Network changed: forget stale hints and try again right away. */
    fun onNetworkChanged() {
        discovery.clearVolatile()
        kick.tryEmit(Unit)
    }

    // ---- SessionHandler -------------------------------------------------------------

    override suspend fun onHello(session: Session): Boolean {
        val peer = session.peer ?: return false
        if (!_running.value) return false
        if (peer.deviceId == identity.deviceId) {
            TLog.d(TAG, "ignoring connection to ourselves")
            return false
        }
        sessionsMutex.withLock {
            val existing = _sessions.value[peer.deviceId]
            if (existing != null && existing !== session && existing.state.value !is SessionState.Closed) {
                // Keep the connection dialled by the device with the smaller id.
                val keepNew = if (identity.deviceId < peer.deviceId) session.outbound else !session.outbound
                if (!keepNew) {
                    TLog.d(TAG, "dedupe: dropping new ${if (session.outbound) "outbound" else "inbound"} connection to ${peer.name}")
                    return false
                }
                TLog.d(TAG, "dedupe: replacing existing connection to ${peer.name}")
                existing.close("superseded", quietly = true)
            }
            _sessions.update { it + (peer.deviceId to session) }
        }
        return true
    }

    override suspend fun onPaired(session: Session) {
        val peer = session.peer ?: return
        val addr = session.connection.remoteAddress?.let { "${it.address.hostAddress}:${it.port}" }
        trust.recordContact(peer.deviceId, addr, peer.name)
        suppressed.update { it - peer.deviceId }
        for (f in features) {
            try {
                f.onPaired(session)
            } catch (e: IOException) {
                TLog.w(TAG, "feature onPaired failed: ${e.message}")
                return
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                TLog.e(TAG, "feature onPaired crashed", e)
            }
        }
    }

    override suspend fun onMessage(session: Session, envelope: Envelope) {
        when {
            envelope.pair_request != null -> pairing.onPairRequest(session, envelope.pair_request)
            envelope.pair_response != null -> pairing.onPairResponse(session, envelope.pair_response)
            envelope.pair_confirm != null -> pairing.onPairConfirm(session)
            envelope.pair_reject != null -> pairing.onPairReject(session, envelope.pair_reject)
            envelope.unpair != null -> {
                val id = session.peer?.deviceId ?: return
                TLog.i(TAG, "peer ${session.peer?.name} unpaired us")
                val wasPaired = session.isPaired
                trust.remove(id)
                // Keep an already-unpaired session open so the user can re-pair over it.
                if (wasPaired) session.close("unpaired by peer")
            }
            envelope.stream_open != null -> session.close("secondary streams are not supported in M1")
            else -> {
                var handled = false
                for (f in features) {
                    try {
                        if (f.onMessage(session, envelope)) {
                            handled = true
                            break
                        }
                    } catch (e: IOException) {
                        TLog.w(TAG, "feature failed to answer: ${e.message}")
                        return
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        TLog.e(TAG, "feature crashed on message", e)
                    }
                }
                if (!handled) TLog.d(TAG, "unhandled frame seq=${envelope.seq} from ${session.peer?.name}")
            }
        }
    }

    override suspend fun onClosed(session: Session, reason: String) {
        val id = session.peer?.deviceId
        if (id != null) {
            sessionsMutex.withLock {
                if (_sessions.value[id] === session) _sessions.update { it - id }
            }
            if (reason != "superseded") {
                // No kick here: dialLoop already observes the Closed state and applies backoff.
                TLog.i(TAG, "session with ${session.peer?.name} closed: $reason")
            }
        }
        pairing.onSessionClosed(session)
        features.forEach { runCatching { it.onClosed(session) } }
    }

    // ---- EngineContext --------------------------------------------------------------

    override fun pairedSessions(): List<Session> = _sessions.value.values.filter { it.isPaired }

    // ---- Public operations ----------------------------------------------------------

    /**
     * UI-driven connect: tries [addresses] in order until a TLS handshake + Hello
     * succeeds. With [expectedId] the peer's fingerprint must match (QR / known desktop).
     */
    suspend fun connectTo(addresses: List<InetSocketAddress>, expectedId: String? = null): Result<Session> {
        if (!_running.value) {
            start()
            withTimeoutOrNull(5_000) { running.first { it } } ?: return Result.failure(IOException("service not running"))
        }
        expectedId?.let { id ->
            _sessions.value[id]?.takeIf { it.state.value !is SessionState.Closed }?.let { return Result.success(it) }
            suppressed.update { it - id }
            _dialing.update { it + id }
        }
        try {
            var last: Exception? = null
            for (addr in addresses) {
                try {
                    val session = dial(addr, expectedId)
                    val state = session.awaitHello()
                    if (state is SessionState.Closed) {
                        last = IOException(state.reason)
                        continue
                    }
                    return Result.success(session)
                } catch (e: IOException) {
                    TLog.d(TAG, "connect to $addr failed: ${e.message}")
                    last = e
                }
            }
            return Result.failure(last ?: IOException("no addresses"))
        } finally {
            expectedId?.let { id -> _dialing.update { it - id } }
        }
    }

    /** User asked to disconnect; auto-reconnect pauses until [reconnect] or a successful pairing. */
    fun disconnect(desktopId: String) {
        suppressed.update { it + desktopId }
        _sessions.value[desktopId]?.close("disconnected by user")
    }

    fun reconnect(desktopId: String) {
        suppressed.update { it - desktopId }
        kick.tryEmit(Unit)
    }

    suspend fun unpair(desktopId: String) {
        // Drop trust first so the dial loop cannot redial this desktop as "paired"
        // between the session closing and the store update landing.
        trust.remove(desktopId)
        val session = _sessions.value[desktopId]
        if (session != null) {
            runCatching { session.send { seq -> Envelope(seq = seq, unpair = Unpair()) } }
            session.close("unpaired")
        }
        suppressed.update { it - desktopId }
    }

    // ---- Internals ------------------------------------------------------------------

    private suspend fun localInfo(): LocalInfo = LocalInfo(
        deviceId = identity.deviceId,
        name = settings.current().deviceName,
        appVersion = appVersion,
    )

    private suspend fun dial(address: InetSocketAddress, expectedId: String?): Session {
        val info = localInfo()
        return withContext(Dispatchers.IO) {
            val socket = tls.connect(address)
            val (fp, cert) = TlsContextFactory.peerFingerprint(socket)
            if (expectedId != null && fp != expectedId) {
                runCatching { socket.close() }
                throw IOException("peer identity mismatch at $address")
            }
            val connection = Connection(socket, outbound = true, peerFingerprint = fp, peerCertificate = cert)
            Session(connection, info, trust::get, scope, this@TetherEngine).also { it.start() }
        }
    }

    private suspend fun acceptLoop() {
        var backoff = 1_000L
        while (scope.isActive && runJob?.isActive == true) {
            try {
                val srv = withContext(Dispatchers.IO) { tls.serverSocket() }
                server = srv
                _listening.value = true
                backoff = 1_000L
                TLog.i(TAG, "listening on :${Protocol.PORT}")
                while (scope.isActive && !srv.isClosed) {
                    val socket = withContext(Dispatchers.IO) { srv.accept() as SSLSocket }
                    scope.launch(Dispatchers.IO) { accepted(socket) }
                }
            } catch (e: IOException) {
                if (runJob?.isActive != true) return
                TLog.w(TAG, "listen failed: ${e.message}; retry in ${backoff}ms")
            } finally {
                _listening.value = false
            }
            delay(backoff)
            backoff = (backoff * 2).coerceAtMost(30_000L)
        }
    }

    private suspend fun accepted(socket: SSLSocket) {
        try {
            tls.prepareServerSide(socket)
            val (fp, cert) = TlsContextFactory.peerFingerprint(socket)
            val connection = Connection(socket, outbound = false, peerFingerprint = fp, peerCertificate = cert)
            Session(connection, localInfo(), trust::get, scope, this).start()
        } catch (e: Exception) {
            TLog.d(TAG, "inbound handshake failed from ${socket.inetAddress}: ${e.message}")
            runCatching { socket.close() }
        }
    }

    /** Keeps one dialer coroutine per trusted desktop that is not connected or suppressed. */
    private suspend fun reconnectSupervisor() {
        combine(trust.desktops, _sessions, suppressed) { desktops, sessions, sup ->
            desktops.map { it.id }.filter { it !in sessions && it !in sup }.toSet() to desktops.map { it.id }.toSet()
        }.collect { (wanted, all) ->
            synchronized(dialers) {
                dialers.keys.filter { it !in all || it in suppressed.value }.forEach { dialers.remove(it)?.cancel() }
                for (id in wanted) {
                    if (dialers[id]?.isActive != true) {
                        dialers[id] = scope.launch { dialLoop(id) }
                    }
                }
            }
        }
    }

    private suspend fun dialLoop(id: String) {
        var backoff = Protocol.RECONNECT_MIN_MS
        while (scope.isActive) {
            val live = _sessions.value[id]
            if (live != null) {
                // Connected (possibly inbound). Wait for it to go away, then start fresh.
                val since = System.currentTimeMillis()
                live.state.first { it is SessionState.Closed }
                if (System.currentTimeMillis() - since >= STABLE_CONNECTION_MS) {
                    backoff = Protocol.RECONNECT_MIN_MS
                    continue
                }
                // Died right after Hello (peer refusing us?): back off instead of hammering.
                // A plain delay on purpose: discovery kicks must not bypass this backoff.
                delay(backoff)
                backoff = (backoff * 2).coerceAtMost(Protocol.RECONNECT_MAX_MS)
                continue
            }
            val record = trust.get(id) ?: return
            val candidates = LinkedHashSet<InetSocketAddress>()
            candidates += discovery.addressesFor(id)
            record.lastAddresses.mapNotNull { HostPort.parse(it) }.forEach {
                candidates += InetSocketAddress.createUnresolved(it.host, it.port)
            }
            var connected = false
            if (candidates.isNotEmpty()) {
                _dialing.update { it + id }
                try {
                    for (addr in candidates) {
                        val resolved = if (addr.isUnresolved) InetSocketAddress(addr.hostString, addr.port) else addr
                        if (resolved.isUnresolved) continue
                        try {
                            val session = dial(resolved, id)
                            val state = session.awaitHello()
                            if (state !is SessionState.Closed) {
                                connected = true
                                break
                            }
                        } catch (e: IOException) {
                            TLog.d(TAG, "reconnect to ${record.name} via $resolved failed: ${e.message}")
                        }
                    }
                } finally {
                    _dialing.update { it - id }
                }
            }
            if (connected) {
                backoff = Protocol.RECONNECT_MIN_MS
                continue
            }
            withTimeoutOrNull(backoff) { kick.first() }
            backoff = (backoff * 2).coerceAtMost(Protocol.RECONNECT_MAX_MS)
        }
    }

    private companion object {
        const val TAG = "Engine"
        const val STABLE_CONNECTION_MS = 10_000L
    }
}
