// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.pairing

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlin.coroutines.coroutineContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import okio.ByteString
import okio.ByteString.Companion.toByteString
import org.tether.android.core.TLog
import org.tether.android.core.TrustedDesktop
import org.tether.android.core.TrustedDesktopStore
import org.tether.android.transport.PeerInfo
import org.tether.android.transport.Protocol
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.PairConfirm
import org.tether.proto.v1.PairReject
import org.tether.proto.v1.PairRequest
import org.tether.proto.v1.PairResponse
import org.tether.proto.v1.PairReveal
import java.io.IOException
import java.security.MessageDigest

/** What pairing needs from a session; [org.tether.android.transport.Session] in production, a fake in tests. */
interface PairingLink {
    /** The peer's validated `Hello`, null before it arrived. */
    val peer: PeerInfo?

    /** Remote IP address as text, the key for the per-address limits. */
    val remoteHost: String?

    /** "host:port" the peer was reached at, stored with the trust record. */
    val remoteEndpoint: String?

    /** DER of the peer's TLS leaf certificate; this is what gets pinned. */
    val peerCertificateDer: ByteArray?

    suspend fun send(build: (seq: Long) -> Envelope)

    fun closeLink(reason: String)

    /** Pairing just completed: lift the frame limit for peers that are not trusted. Must not block. */
    fun allowTrustedFrames()

    /** Upgrades the session to paired and starts the features. */
    suspend fun markPaired(record: TrustedDesktop)
}

sealed interface PairingState {
    data object Idle : PairingState

    /** We sent PairRequest and wait for the PairResponse. */
    data class AwaitingResponse(val peer: PeerInfo) : PairingState

    /**
     * The PC sent a `PairRequest{commitment}`, we answered with our nonce and wait for its
     * `PairReveal`. There is no code yet and nothing to confirm; the UI shows at most a
     * neutral "waiting" line and no notification is posted.
     */
    data class AwaitingReveal(val peer: PeerInfo) : PairingState

    /** SAS is known; waiting for the user (ours) and/or the peer's PairConfirm. */
    data class ShowSas(
        val peer: PeerInfo,
        val sas: String,
        val weConfirmed: Boolean,
        val peerConfirmed: Boolean,
        /** Epoch ms when the 60 s window (counted from PairRequest) expires. */
        val deadlineMs: Long,
        /** True when the desktop initiated (we are the responder). */
        val inbound: Boolean,
    ) : PairingState

    data class Completed(val desktop: TrustedDesktop) : PairingState

    /**
     * [reason] is one of [PairingReason]. [fromPeer] tells a `PairReject` sent by the PC
     * from a failure found on this phone; [qr] is true when the QR code was used.
     */
    data class Failed(
        val peer: PeerInfo?,
        val reason: String,
        val fromPeer: Boolean = false,
        val qr: Boolean = false,
    ) : PairingState
}

/** `PairReject.reason` values of the protocol, plus reasons that never go on the wire. */
object PairingReason {
    const val USER = "user"
    const val TIMEOUT = "timeout"
    const val MISMATCH = "mismatch"
    const val BUSY = "busy"
    const val UPGRADE = "upgrade"
    const val RATE = "rate"

    // Local only.
    const val DISCONNECTED = "disconnected"
    const val IDENTITY = "identity"
    const val PROTOCOL = "protocol"
}

/**
 * Pairing per docs/reference/protocol.md "Pairing" and ADR-0020. One pairing at a time; a
 * second inbound request is answered with `PairReject{reason = "busy"}`. Owns the 60 s
 * timeout and applies [limiter] to requests that arrive from the network.
 *
 * Code pairing commits before it reveals:
 *  - phone initiates: `PairRequest{commitment}` → `PairResponse{nonce}` → `PairReveal{nonce}`, show the code;
 *  - PC initiates: on `PairRequest{commitment}` answer `PairResponse{nonce}` and show nothing;
 *    on `PairReveal` check the commitment, then show the code.
 * QR pairing keeps `PairRequest{nonce, qr_proof}` and has no reveal.
 */
class PairingManager(
    private val localDeviceId: () -> String,
    private val trust: TrustedDesktopStore,
    private val scope: CoroutineScope,
    /** Told about an inbound request once its code may be shown (posts the notification). */
    private val onInboundRequest: (PeerInfo) -> Unit = {},
    private val now: () -> Long = System::currentTimeMillis,
    private val limiter: PairingLimiter = PairingLimiter(now),
) {
    private val _state = MutableStateFlow<PairingState>(PairingState.Idle)
    val state: StateFlow<PairingState> = _state.asStateFlow()

    private enum class Role { INITIATOR, RESPONDER }

    private val mutex = Mutex()
    @Volatile private var link: PairingLink? = null
    private var role = Role.INITIATOR
    private var usedQr = false

    /** True when the user of this phone started the pairing in progress (limits and quiet failures do not apply). */
    private var userStarted = false
    private var myNonce: ByteArray? = null
    private var peerNonce: ByteArray? = null
    private var commitment: ByteArray? = null
    private var startedAtMs = 0L
    private var sentConfirm = false
    private var receivedConfirm = false
    private var timeoutJob: Job? = null

    /** Clears a terminal state so the UI can start over. */
    fun reset() {
        if (_state.value is PairingState.Completed || _state.value is PairingState.Failed) {
            _state.value = PairingState.Idle
        }
    }

    /** True while [link] carries the pairing in progress; such a session is never evicted. */
    fun isPairingOn(link: PairingLink): Boolean = this.link === link && _state.value.isActive()

    /**
     * Phone-initiated pairing on an unpaired [link]. With [qr] set, the QR fast path
     * is used: proof in the request, auto-confirm on `qr_accepted`. Never rate limited.
     */
    suspend fun start(link: PairingLink, qr: QrPairing? = null) {
        val peer = link.peer ?: run {
            _state.value = PairingState.Failed(null, PairingReason.PROTOCOL)
            return
        }
        mutex.withLock {
            if (_state.value.isActive()) {
                if (_state.value is PairingState.AwaitingReveal && !userStarted) {
                    // A request from the network that has shown nothing yet does not block the user.
                    TLog.i(TAG, "dropping the pending inbound request: the user started pairing")
                    sendReject(PairingReason.BUSY)
                    cleanup()
                } else {
                    // The pairing on screen goes on; the UI is already showing it.
                    TLog.i(TAG, "pairing already in progress; not starting another")
                    return
                }
            }
            if (qr != null && qr.deviceId != peer.deviceId) {
                _state.value = PairingState.Failed(peer, PairingReason.IDENTITY, qr = true)
                link.closeLink("qr identity mismatch")
                return
            }
            if (qr == null && !peer.has(Protocol.CAP_PAIR_COMMIT)) {
                // An older PC would compute a code from nonces sent in the clear (ADR-0020). Send nothing.
                TLog.w(TAG, "${peer.name} lacks ${Protocol.CAP_PAIR_COMMIT}; code pairing refused")
                _state.value = PairingState.Failed(peer, PairingReason.UPGRADE)
                return
            }
            begin(link, Role.INITIATOR, user = true)
            usedQr = qr != null
            val nonce = Sas.randomNonce()
            myNonce = nonce
            val request = if (qr != null) {
                PairRequest(nonce = nonce.toByteString(), qr_proof = Sas.qrProof(qr.secret, localDeviceId()).toByteString())
            } else {
                PairRequest(commitment = Sas.commitment(localDeviceId(), nonce).toByteString())
            }
            _state.value = PairingState.AwaitingResponse(peer)
            try {
                link.send { seq -> Envelope(seq = seq, pair_request = request) }
            } catch (e: IOException) {
                fail(peer, PairingReason.DISCONNECTED)
            }
        }
    }

    /** Desktop-initiated pairing: routed here by the engine on `PairRequest`. */
    suspend fun onPairRequest(link: PairingLink, req: PairRequest) {
        val peer = link.peer ?: return
        mutex.withLock {
            var collision = false
            if (this.link === link && _state.value.isActive()) {
                if (_state.value is PairingState.AwaitingResponse && role == Role.INITIATOR) {
                    // Both sides asked at once: the request of the smaller device id stands.
                    if (localDeviceId() < peer.deviceId) {
                        TLog.d(TAG, "simultaneous requests: ours stands")
                        return
                    }
                    TLog.d(TAG, "simultaneous requests: acting as responder")
                    collision = true
                } else {
                    TLog.d(TAG, "ignoring a repeated PairRequest from ${peer.name}")
                    return
                }
            }
            if (!collision) {
                if (limiter.onRequest(link.remoteHost, peer.deviceId) == PairingLimiter.Verdict.RATE) {
                    TLog.i(TAG, "pair request from ${link.remoteHost} refused: rate")
                    reject(link, PairingReason.RATE)
                    return
                }
                if (_state.value.isActive()) {
                    TLog.i(TAG, "rejecting pair request from ${peer.name}: busy")
                    reject(link, PairingReason.BUSY)
                    return
                }
            }
            // The phone never issues QR secrets, so a proof is never valid here: without a
            // commitment this is the exchange from before ADR-0020.
            if (req.commitment.size != COMMITMENT_BYTES) {
                TLog.i(TAG, "pair request from ${peer.name} without a commitment: upgrade")
                if (collision) {
                    sendReject(PairingReason.UPGRADE)
                    fail(peer, PairingReason.UPGRADE)
                } else {
                    reject(link, PairingReason.UPGRADE)
                }
                return
            }
            begin(link, Role.RESPONDER, user = collision)
            commitment = req.commitment.toByteArray()
            val nonce = Sas.randomNonce()
            myNonce = nonce
            _state.value = PairingState.AwaitingReveal(peer)
            try {
                link.send { seq -> Envelope(seq = seq, pair_response = PairResponse(nonce = nonce.toByteString(), qr_accepted = false)) }
            } catch (e: IOException) {
                end(peer, PairingReason.DISCONNECTED)
            }
            // No code, no prompt, no notification before the reveal.
        }
    }

    /** Initiator's nonce: check it against the commitment, then (and only then) show the code. */
    suspend fun onPairReveal(link: PairingLink, reveal: PairReveal) {
        mutex.withLock {
            if (this.link !== link) return
            val peer = link.peer ?: return
            // A second reveal, or one without a pending request, is ignored.
            if (_state.value !is PairingState.AwaitingReveal) return
            val committed = commitment ?: return
            val mine = myNonce ?: return
            val nonce = reveal.nonce.toByteArray()
            val valid = nonce.size == Sas.NONCE_BYTES &&
                MessageDigest.isEqual(Sas.commitment(peer.deviceId, nonce), committed)
            if (!valid) {
                TLog.w(TAG, "reveal from ${peer.name} does not match its commitment")
                sendReject(PairingReason.MISMATCH)
                limiter.onFailure(link.remoteHost, peer.deviceId)
                end(peer, PairingReason.MISMATCH)
                link.closeLink("pairing commitment mismatch")
                return
            }
            peerNonce = nonce
            commitment = null
            _state.value = PairingState.ShowSas(
                peer = peer, sas = Sas.compute(localDeviceId(), mine, peer.deviceId, nonce),
                weConfirmed = false, peerConfirmed = false,
                deadlineMs = startedAtMs + Protocol.PAIRING_TIMEOUT_MS, inbound = true,
            )
            if (!userStarted) onInboundRequest(peer)
        }
    }

    suspend fun onPairResponse(link: PairingLink, res: PairResponse) {
        mutex.withLock {
            if (this.link !== link) return
            val peer = link.peer ?: return
            if (role != Role.INITIATOR || _state.value !is PairingState.AwaitingResponse) return
            val mine = myNonce ?: return
            if (res.nonce.size != Sas.NONCE_BYTES) {
                sendReject(PairingReason.MISMATCH)
                fail(peer, PairingReason.PROTOCOL)
                return
            }
            val theirs = res.nonce.toByteArray()
            if (usedQr) {
                // `qr_accepted` only counts when we sent a proof; without it there is no
                // commitment on this exchange and a code would prove nothing.
                if (!res.qr_accepted) {
                    sendReject(PairingReason.MISMATCH)
                    fail(peer, PairingReason.MISMATCH, fromPeer = true)
                    return
                }
            } else {
                try {
                    link.send { seq -> Envelope(seq = seq, pair_reveal = PairReveal(nonce = mine.toByteString())) }
                } catch (e: IOException) {
                    fail(peer, PairingReason.DISCONNECTED)
                    return
                }
            }
            peerNonce = theirs
            _state.value = PairingState.ShowSas(
                peer = peer, sas = Sas.compute(localDeviceId(), mine, peer.deviceId, theirs),
                weConfirmed = false, peerConfirmed = false,
                deadlineMs = startedAtMs + Protocol.PAIRING_TIMEOUT_MS, inbound = false,
            )
            if (usedQr) {
                TLog.i(TAG, "QR proof accepted by ${peer.name}; auto-confirming")
                confirmLocked()
            }
        }
    }

    suspend fun onPairConfirm(link: PairingLink) {
        mutex.withLock {
            if (this.link !== link) return
            // Ignored before a valid reveal (responder) and before PairResponse (initiator):
            // in both cases the code is not on screen yet.
            val s = _state.value as? PairingState.ShowSas ?: return
            receivedConfirm = true
            _state.value = s.copy(peerConfirmed = true)
            maybeComplete()
        }
    }

    suspend fun onPairReject(link: PairingLink, reject: PairReject) {
        mutex.withLock {
            if (this.link !== link || !_state.value.isActive()) return
            countRequesterGaveUp(link)
            end(link.peer, reject.reason.ifBlank { PairingReason.USER }, fromPeer = true)
        }
    }

    /** Called by the engine when any session closes. */
    suspend fun onSessionClosed(link: PairingLink) {
        mutex.withLock {
            if (this.link === link && _state.value.isActive()) {
                countRequesterGaveUp(link)
                end(link.peer, PairingReason.DISCONNECTED)
            }
        }
    }

    /** User tapped Confirm. */
    suspend fun confirm() = mutex.withLock { confirmLocked() }

    /** User tapped Reject or Cancel. */
    suspend fun reject() = mutex.withLock {
        if (!_state.value.isActive()) return@withLock
        val l = link
        val peer = l?.peer
        sendReject(PairingReason.USER)
        if (role == Role.RESPONDER && !userStarted && peer != null) limiter.onFailure(l.remoteHost, peer.deviceId)
        fail(peer, PairingReason.USER)
    }

    private suspend fun confirmLocked() {
        val s = _state.value as? PairingState.ShowSas ?: return
        if (sentConfirm) return
        sentConfirm = true
        try {
            link?.send { seq -> Envelope(seq = seq, pair_confirm = PairConfirm()) }
        } catch (e: IOException) {
            fail(s.peer, PairingReason.DISCONNECTED)
            return
        }
        _state.value = s.copy(weConfirmed = true)
        maybeComplete()
    }

    private suspend fun maybeComplete() {
        if (!sentConfirm || !receivedConfirm) return
        val l = link ?: return
        val peer = l.peer ?: return
        val der = l.peerCertificateDer ?: run {
            fail(peer, PairingReason.PROTOCOL)
            return
        }
        val record = TrustedDesktop(
            id = peer.deviceId,
            name = peer.name,
            kind = peer.kind.value,
            certPem = TrustedDesktop.pemOf(der),
            pairedAt = now(),
            lastAddresses = listOfNotNull(l.remoteEndpoint),
            lastSeen = now(),
        )
        trust.add(record)
        limiter.onPaired(l.remoteHost, peer.deviceId)
        l.allowTrustedFrames()
        TLog.i(TAG, "paired with ${peer.name}")
        _state.value = PairingState.Completed(record)
        cleanup()
        // Features send DeviceInfo/Battery/notification snapshot here; keep that off the pairing mutex.
        scope.launch { l.markPaired(record) }
    }

    private fun begin(link: PairingLink, role: Role, user: Boolean) {
        cleanup()
        this.link = link
        this.role = role
        this.userStarted = user
        startedAtMs = now()
        timeoutJob = scope.launch {
            val self = coroutineContext[Job]
            if (role == Role.RESPONDER) {
                // Nothing is on screen until the reveal; do not hold the single slot for a minute.
                delay(Protocol.PAIR_REVEAL_TIMEOUT_MS)
                mutex.withLock {
                    if (timeoutJob === self && _state.value is PairingState.AwaitingReveal) timedOut(link)
                }
                delay(Protocol.PAIRING_TIMEOUT_MS - Protocol.PAIR_REVEAL_TIMEOUT_MS)
            } else {
                delay(Protocol.PAIRING_TIMEOUT_MS)
            }
            mutex.withLock {
                if (timeoutJob === self && _state.value.isActive()) timedOut(link)
            }
        }
    }

    /**
     * A code request from the network that we answered and that its requester then drops
     * (its own `PairReject`, or the connection) counts as rejected: otherwise a stranger
     * could raise a prompt, drop it and repeat.
     */
    private fun countRequesterGaveUp(link: PairingLink) {
        val peer = link.peer ?: return
        if (role == Role.RESPONDER && !userStarted) limiter.onFailure(link.remoteHost, peer.deviceId)
    }

    private suspend fun timedOut(link: PairingLink) {
        val peer = link.peer
        sendReject(PairingReason.TIMEOUT)
        if (role == Role.RESPONDER && !userStarted && peer != null) limiter.onFailure(link.remoteHost, peer.deviceId)
        // Not cancelled from inside itself: cleanup() below drops the job reference only.
        timeoutJob = null
        end(peer, PairingReason.TIMEOUT)
    }

    private suspend fun sendReject(reason: String) {
        link?.let { reject(it, reason) }
    }

    private suspend fun reject(link: PairingLink, reason: String) {
        runCatching { link.send { seq -> Envelope(seq = seq, pair_reject = PairReject(reason = reason)) } }
    }

    /**
     * Ends the pairing in progress. A request from the network that never reached the
     * code (still waiting for its reveal) ends without a trace: the user saw nothing, so
     * there is nothing to report.
     */
    private fun end(peer: PeerInfo?, reason: String, fromPeer: Boolean = false) {
        if (_state.value is PairingState.AwaitingReveal && !userStarted) {
            TLog.i(TAG, "inbound request ended before its code was shown: $reason")
            _state.value = PairingState.Idle
            cleanup()
        } else {
            fail(peer, reason, fromPeer)
        }
    }

    private fun fail(peer: PeerInfo?, reason: String, fromPeer: Boolean = false) {
        TLog.w(TAG, "pairing failed: $reason")
        _state.value = PairingState.Failed(peer, reason, fromPeer = fromPeer, qr = usedQr)
        cleanup()
    }

    private fun cleanup() {
        timeoutJob?.cancel()
        timeoutJob = null
        link = null
        usedQr = false
        userStarted = false
        myNonce = null
        peerNonce = null
        commitment = null
        sentConfirm = false
        receivedConfirm = false
    }

    private fun PairingState.isActive() =
        this is PairingState.AwaitingResponse || this is PairingState.AwaitingReveal || this is PairingState.ShowSas

    private companion object {
        const val TAG = "Pairing"
        const val COMMITMENT_BYTES = 32
    }
}
