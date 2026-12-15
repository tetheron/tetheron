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
import org.tether.proto.v1.Disconnect
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.Unpair
import java.io.IOException
import java.net.InetSocketAddress
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLSocket

/**
 * Owns the listening socket, all sessions, the dedupe rule, the reconnect loop and the
 * hold table (ADR-0012). Lives for the process; [start]/[stop] are driven by the
 * foreground service.
 */
class TetherEngine(
    private val identityDeferred: Deferred<Identity>,
    private val settings: SettingsRepository,
    private val trust: TrustedDesktopStore,
    private val discovery: DiscoveryRepository,
    private val pairing: PairingManager,
    private val features: List<Feature>,
    private val streams: StreamManager,
    /** Capability list for the next Hello; evaluated per connection (permissions may change). */
    private val capabilities: () -> List<String>,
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

    /** Desktops under an intentional-disconnect hold; auto-reconnect skips them (ADR-0012). */
    private val holdSet = HoldSet()
    val holds: StateFlow<Map<String, Hold>> = holdSet.holds

    private val kick = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    private val sessionsMutex = Mutex()
    private val dialers = HashMap<String, Job>()

    /**
     * Accepted connections in the TLS handshake or waiting for their first frame (32 in
     * total, 4 per remote address); excess sockets are closed at once.
     */
    private val handshakes = HandshakeGate()

    /**
     * Accepted sessions past Hello whose peer is not trusted (8 in total, 2 per remote
     * address). Sessions this phone dialled are not counted and never evicted: only the
     * user creates them (find-PC screen, QR code, manual address), one per tap, and the
     * limits exist for what a stranger can open from the network.
     */
    private val unpaired = UnpairedSessionTable<Session>()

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
                launch { liftShutdownHoldsOnDiscovery() }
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
        val open = _sessions.value.values.toList()
        unpaired.clear()
        _sessions.value = emptyMap()
        _dialing.value = emptySet()
        holdSet.clearAll()
        streams.cancelAll()
        job.cancel()
        // Tell paired desktops this is a shutdown, not a network failure (ADR-0012), then close.
        // Sessions live on the engine scope, not on runJob, so this outlives the cancel above.
        scope.launch {
            withTimeoutOrNull(1_500) {
                for (s in open) {
                    if (s.isPaired && s.peer?.has("disconnect") == true) {
                        runCatching { s.send { seq -> Envelope(seq = seq, disconnect = Disconnect(hold_seconds = 0, reason = "shutdown")) } }
                    }
                }
            }
            open.forEach { it.close("service stopped") }
        }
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
                unpaired.remove(existing)
                existing.close("superseded", quietly = true)
            }
            if (!session.outbound && trust.get(peer.deviceId) == null) {
                val address = session.remoteHost ?: "?"
                when (val admission = unpaired.admit(session, address) { pairing.isPairingOn(it) }) {
                    UnpairedSessionTable.Admission.Refused -> {
                        TLog.w(TAG, "too many unpaired sessions, all of them pairing; refusing $address")
                        return false
                    }
                    is UnpairedSessionTable.Admission.Admitted -> admission.evicted?.let { old ->
                        TLog.i(TAG, "unpaired session limit: closing the oldest idle one for $address")
                        old.close("replaced by a newer unpaired connection")
                    }
                }
            }
            _sessions.update { it + (peer.deviceId to session) }
        }
        return true
    }

    override suspend fun onPaired(session: Session) {
        val peer = session.peer ?: return
        unpaired.remove(session)
        val addr = session.connection.remoteAddress?.let { "${it.address.hostAddress}:${it.port}" }
        trust.recordContact(peer.deviceId, addr, peer.name)
        // A successful connection in either direction lifts a hold (the peer dialled in, or we did on user action).
        holdSet.clear(peer.deviceId)
        for (f in features) {
            try {
                f.onPaired(session)
            } catch (e: IOException) {
                TLog.w(TAG, "feature onPaired failed: ${e.message}")
                continue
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
            envelope.pair_reveal != null -> pairing.onPairReveal(session, envelope.pair_reveal)
            envelope.pair_confirm != null -> pairing.onPairConfirm(session)
            envelope.pair_reject != null -> pairing.onPairReject(session, envelope.pair_reject)
            envelope.unpair != null -> {
                val id = session.peer?.deviceId ?: return
                TLog.i(TAG, "peer ${session.peer?.name} unpaired us")
                val wasPaired = session.isPaired
                trust.remove(id)
                holdSet.clear(id)
                // Keep an already-unpaired session open so the user can re-pair over it.
                if (wasPaired) session.close("unpaired by peer")
            }
            envelope.disconnect != null -> {
                val id = session.peer?.deviceId ?: return
                val d = envelope.disconnect
                TLog.i(TAG, "peer ${session.peer?.name} disconnected on purpose (reason=${d.reason}, hold=${d.hold_seconds}s)")
                holdSet.holdFromPeer(id, d.hold_seconds, d.reason)
                // The sender closes; we only make sure the dial loop does not come back.
            }
            envelope.transfer_cancel != null -> {
                session.peer?.deviceId?.let { streams.onTransferCancel(it, envelope.transfer_cancel) }
            }
            envelope.transfer_progress != null -> {
                session.peer?.deviceId?.let { streams.onTransferProgress(it, envelope.transfer_progress) }
            }
            envelope.stream_open != null -> {
                TLog.w(TAG, "StreamOpen on the control connection from ${session.peer?.name}; ignored (streams use their own connection)")
            }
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
        unpaired.remove(session)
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

    override fun sessionFor(peerId: String): Session? = _sessions.value[peerId]?.takeIf { it.isPaired }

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
            holdSet.clear(id)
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

    /**
     * User asked to disconnect (ADR-0012): announce `Disconnect{0, "user"}` when the peer
     * understands it, close, and hold until [reconnect], a pairing, or the peer dials in.
     */
    fun disconnect(desktopId: String) {
        holdSet.holdLocal(desktopId)
        val session = _sessions.value[desktopId] ?: return
        scope.launch {
            if (session.isPaired && session.peer?.has("disconnect") == true) {
                withTimeoutOrNull(1_500) {
                    runCatching { session.send { seq -> Envelope(seq = seq, disconnect = Disconnect(hold_seconds = 0, reason = "user")) } }
                }
            }
            session.close("disconnected by user")
        }
    }

    fun reconnect(desktopId: String) {
        holdSet.clear(desktopId)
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
        holdSet.clear(desktopId)
    }

    /**
     * Opens a verified TLS connection to [peerId] for a secondary stream: the control
     * connection's remote address on the desktop's fixed port (docs/reference/protocol.md
     * "Secondary streams"). Throws if the peer is not connected or the identity mismatches.
     */
    suspend fun dialStream(peerId: String): Connection {
        val session = sessionFor(peerId) ?: throw IOException("not connected to ${peerId.take(8)}")
        val remote = session.connection.remoteAddress ?: throw IOException("no remote address")
        val target = InetSocketAddress(remote.address, Protocol.PORT)
        return withContext(Dispatchers.IO) {
            val socket = tls.connect(target)
            val (fp, cert) = TlsContextFactory.peerFingerprint(socket)
            if (fp != peerId) {
                runCatching { socket.close() }
                throw IOException("stream peer identity mismatch at $target")
            }
            Connection(socket, outbound = true, peerFingerprint = fp, peerCertificate = cert)
        }
    }

    // ---- Internals ------------------------------------------------------------------

    private suspend fun localInfo(): LocalInfo = LocalInfo(
        deviceId = identity.deviceId,
        name = settings.current().deviceName,
        appVersion = appVersion,
        capabilities = capabilities(),
    )

    private suspend fun dial(address: InetSocketAddress, expectedId: String?): Session {
        val info = localInfo()
        return withContext(Dispatchers.IO) {
            val socket = tls.connect(address)
            val (fp, cert) = TlsContextFactory.peerFingerprint(socket)
            // docs/reference/protocol.md "Limits before pairing": a session we dialled is closed when the
            // peer that answers is not the device we meant to reach, so a false discovery record
            // cannot make the phone collect sessions. Stricter than the rule on purpose: another
            // *trusted* device answering is closed too (the QR code and the reconnect loop both
            // need exactly that id). The caller sees a failed dial and applies its backoff.
            if (expectedId != null && fp != expectedId) {
                runCatching { socket.close() }
                TLog.w(TAG, "$address answered as ${fp.take(8)}…, expected ${expectedId.take(8)}…; closed")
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
                    val address = socket.inetAddress?.hostAddress ?: "?"
                    if (!handshakes.tryEnter(address)) {
                        TLog.w(TAG, "too many connections not past their first frame; refusing $address")
                        runCatching { socket.close() }
                        continue
                    }
                    scope.launch(Dispatchers.IO) {
                        // Left once: early for a trusted certificate, else when the first frame is in.
                        val left = java.util.concurrent.atomic.AtomicBoolean(false)
                        val leave = { if (left.compareAndSet(false, true)) handshakes.leave(address) }
                        try {
                            accepted(socket, leave)
                        } finally {
                            leave()
                        }
                    }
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

    /**
     * Inbound connection: after TLS the first frame decides. `StreamOpen` from a trusted
     * desktop → secondary stream (no Hello); anything else is the peer's Hello and the
     * connection becomes a control session.
     */
    private suspend fun accepted(socket: SSLSocket, leaveHandshakeGate: () -> Unit) {
        var connection: Connection? = null
        // Read timeouts restart with every byte; these two bound each phase as a whole.
        var watchdog = scope.launch {
            delay(Protocol.HANDSHAKE_TIMEOUT_MS)
            TLog.d(TAG, "TLS handshake from ${socket.inetAddress} took too long; closing")
            runCatching { socket.close() }
        }
        try {
            tls.prepareServerSide(socket)
            watchdog.cancel()
            val (fp, cert) = TlsContextFactory.peerFingerprint(socket)
            val conn = Connection(socket, outbound = false, peerFingerprint = fp, peerCertificate = cert)
            connection = conn
            // 64 KiB until the certificate is found in the trust store (Connection's default).
            if (trust.get(fp) != null) {
                conn.maxFrameBytes = Protocol.MAX_FRAME_TRUSTED
                // A trusted certificate stops counting once the TLS handshake is done: a paired
                // desktop opens its control connection and up to four streams at the same time.
                leaveHandshakeGate()
            }
            conn.setReadTimeout(Protocol.HELLO_TIMEOUT_MS)
            watchdog = scope.launch {
                delay(Protocol.FIRST_FRAME_TIMEOUT_MS)
                TLog.d(TAG, "no first frame from ${socket.inetAddress} in time; closing")
                conn.close()
            }
            val first = conn.receive() ?: throw IOException("peer closed before its first frame")
            watchdog.cancel()
            val open = first.stream_open
            if (open != null) {
                if (trust.get(fp) == null) {
                    TLog.w(TAG, "stream from untrusted ${fp.take(8)}… refused")
                    conn.close()
                    return
                }
                streams.onInbound(fp, open, conn)
                return
            }
            Session(conn, localInfo(), trust::get, scope, this, firstFrame = first).start()
        } catch (e: Exception) {
            TLog.d(TAG, "inbound handshake failed from ${socket.inetAddress}: ${e.message}")
            connection?.close() ?: runCatching { socket.close() }
        } finally {
            watchdog.cancel()
        }
    }

    /** Keeps one dialer coroutine per trusted desktop that is not connected or held. */
    private suspend fun reconnectSupervisor() {
        var expiryJob: Job? = null
        combine(trust.desktops, _sessions, holdSet.holds) { desktops, sessions, holds ->
            val held = holds.filterValues { !it.expired(System.currentTimeMillis()) }
            Triple(
                desktops.map { it.id }.filter { it !in sessions && it !in held }.toSet(),
                desktops.map { it.id }.toSet(),
                held,
            )
        }.collect { (wanted, all, held) ->
            // Timed holds need a nudge when they lapse; nothing else re-triggers the combine.
            expiryJob?.cancel()
            held.values.mapNotNull { it.untilMs.takeIf { t -> t > 0 } }.minOrNull()?.let { until ->
                expiryJob = scope.launch {
                    delay((until - System.currentTimeMillis()).coerceAtLeast(0))
                    holdSet.prune()
                }
            }
            synchronized(dialers) {
                dialers.keys.filter { it !in all || it in held }.forEach { dialers.remove(it)?.cancel() }
                for (id in wanted) {
                    if (dialers[id]?.isActive != true) {
                        dialers[id] = scope.launch { dialLoop(id) }
                    }
                }
            }
        }
    }

    /** `reason = "shutdown"` holds lift as soon as discovery sees the desktop again (ADR-0012). */
    private suspend fun liftShutdownHoldsOnDiscovery() {
        discovery.desktops.collect { list ->
            for (d in list) {
                if (d.id.isEmpty()) continue
                val h = holdSet.get(d.id) ?: continue
                if (h.liftOnDiscovery && d.lastSeenMs > h.sinceMs) {
                    TLog.i(TAG, "desktop ${d.name} is back after shutdown; lifting hold")
                    holdSet.onDiscovered(d.id)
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
            if (holdSet.isHeld(id)) return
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
            // A successful dial does not reset the backoff: the stable-connection branch above
            // does, once the session has lived STABLE_CONNECTION_MS (docs/reference/protocol.md "Stale trust").
            if (connected) continue
            withTimeoutOrNull(backoff) { kick.first() }
            backoff = (backoff * 2).coerceAtMost(Protocol.RECONNECT_MAX_MS)
        }
    }

    private companion object {
        const val TAG = "Engine"
        const val STABLE_CONNECTION_MS = 10_000L
    }
}
