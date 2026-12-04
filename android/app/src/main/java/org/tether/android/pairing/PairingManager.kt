// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.pairing

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import okio.ByteString.Companion.toByteString
import org.tether.android.core.TLog
import org.tether.android.core.TrustedDesktop
import org.tether.android.core.TrustedDesktopStore
import org.tether.android.transport.PeerInfo
import org.tether.android.transport.Protocol
import org.tether.android.transport.Session
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.PairConfirm
import org.tether.proto.v1.PairReject
import org.tether.proto.v1.PairRequest
import org.tether.proto.v1.PairResponse
import java.io.IOException

sealed interface PairingState {
    data object Idle : PairingState

    /** We sent PairRequest and wait for the PairResponse. */
    data class AwaitingResponse(val peer: PeerInfo) : PairingState

    /** SAS is known; waiting for the user (ours) and/or the peer's PairConfirm. */
    data class ShowSas(
        val peer: PeerInfo,
        val sas: String,
        val weConfirmed: Boolean,
        val peerConfirmed: Boolean,
        /** Epoch ms when the 60 s window expires. */
        val deadlineMs: Long,
        /** True when the desktop initiated (we are the responder). */
        val inbound: Boolean,
    ) : PairingState

    data class Completed(val desktop: TrustedDesktop) : PairingState
    data class Failed(val peer: PeerInfo?, val reason: String) : PairingState
}

/**
 * Pairing per docs/reference/protocol.md. One pairing at a time; a second inbound request is
 * answered with `PairReject{reason = "busy"}`. Owns the 60 s timeout.
 */
class PairingManager(
    private val localDeviceId: () -> String,
    private val trust: TrustedDesktopStore,
    private val scope: CoroutineScope,
    /** Hook for the UI/service to be told about an inbound request (e.g. post a notification). */
    private val onInboundRequest: (PeerInfo) -> Unit = {},
) {
    private val _state = MutableStateFlow<PairingState>(PairingState.Idle)
    val state: StateFlow<PairingState> = _state.asStateFlow()

    private val mutex = Mutex()
    private var session: Session? = null
    private var myNonce: ByteArray? = null
    private var peerNonce: ByteArray? = null
    private var sentConfirm = false
    private var receivedConfirm = false
    private var timeoutJob: Job? = null

    /** Clears a terminal state so the UI can start over. */
    fun reset() {
        if (_state.value is PairingState.Completed || _state.value is PairingState.Failed) {
            _state.value = PairingState.Idle
        }
    }

    /**
     * Phone-initiated pairing on an unpaired [session]. With [qr] set, the QR fast path
     * is used: proof in the request, auto-confirm on `qr_accepted`.
     */
    suspend fun start(session: Session, qr: QrPairing? = null) {
        val peer = session.peer ?: run {
            _state.value = PairingState.Failed(null, "no Hello")
            return
        }
        mutex.withLock {
            if (_state.value.isActive()) {
                _state.value = PairingState.Failed(peer, "busy")
                return
            }
            if (qr != null && qr.deviceId != peer.deviceId) {
                _state.value = PairingState.Failed(peer, "The PC's identity does not match the QR code")
                session.close("qr identity mismatch")
                return
            }
            begin(session)
            val nonce = Sas.randomNonce()
            myNonce = nonce
            val proof = qr?.let { Sas.qrProof(it.secret, localDeviceId()) }
            _state.value = PairingState.AwaitingResponse(peer)
            try {
                session.send { seq ->
                    Envelope(
                        seq = seq,
                        pair_request = PairRequest(
                            nonce = nonce.toByteString(),
                            qr_proof = proof?.toByteString() ?: okio.ByteString.EMPTY,
                        ),
                    )
                }
            } catch (e: IOException) {
                fail(peer, "disconnected")
            }
        }
    }

    /** Desktop-initiated pairing: routed here by the engine on `PairRequest`. */
    suspend fun onPairRequest(session: Session, req: PairRequest) {
        val peer = session.peer ?: return
        mutex.withLock {
            if (_state.value.isActive() && this.session !== session) {
                TLog.i(TAG, "rejecting pair request from ${peer.name}: busy")
                runCatching { session.send { seq -> Envelope(seq = seq, pair_reject = PairReject(reason = "busy")) } }
                return
            }
            if (req.nonce.size != Sas.NONCE_BYTES) {
                runCatching { session.send { seq -> Envelope(seq = seq, pair_reject = PairReject(reason = "mismatch")) } }
                return
            }
            begin(session)
            val nonce = Sas.randomNonce()
            myNonce = nonce
            peerNonce = req.nonce.toByteArray()
            // The phone never issues QR secrets, so a proof from a desktop is never accepted.
            try {
                session.send { seq ->
                    Envelope(seq = seq, pair_response = PairResponse(nonce = nonce.toByteString(), qr_accepted = false))
                }
            } catch (e: IOException) {
                fail(peer, "disconnected")
                return
            }
            val sas = Sas.compute(localDeviceId(), nonce, peer.deviceId, peerNonce!!)
            _state.value = PairingState.ShowSas(
                peer = peer, sas = sas, weConfirmed = false, peerConfirmed = false,
                deadlineMs = System.currentTimeMillis() + Protocol.PAIRING_TIMEOUT_MS, inbound = true,
            )
            onInboundRequest(peer)
        }
    }

    suspend fun onPairResponse(session: Session, res: PairResponse) {
        mutex.withLock {
            if (this.session !== session) return
            val peer = session.peer ?: return
            val mine = myNonce ?: return
            if (_state.value !is PairingState.AwaitingResponse) return
            if (res.nonce.size != Sas.NONCE_BYTES) {
                sendReject("mismatch")
                fail(peer, "bad nonce from PC")
                return
            }
            peerNonce = res.nonce.toByteArray()
            val sas = Sas.compute(localDeviceId(), mine, peer.deviceId, peerNonce!!)
            _state.value = PairingState.ShowSas(
                peer = peer, sas = sas, weConfirmed = false, peerConfirmed = receivedConfirm,
                deadlineMs = System.currentTimeMillis() + Protocol.PAIRING_TIMEOUT_MS, inbound = false,
            )
            if (res.qr_accepted) {
                TLog.i(TAG, "QR proof accepted by ${peer.name}; auto-confirming")
                confirmLocked()
            }
        }
    }

    suspend fun onPairConfirm(session: Session) {
        mutex.withLock {
            if (this.session !== session) return
            receivedConfirm = true
            (_state.value as? PairingState.ShowSas)?.let { _state.value = it.copy(peerConfirmed = true) }
            maybeComplete()
        }
    }

    suspend fun onPairReject(session: Session, reject: PairReject) {
        mutex.withLock {
            if (this.session !== session) return
            fail(session.peer, reject.reason.ifBlank { "rejected" })
        }
    }

    /** Called by the engine when any session closes. */
    suspend fun onSessionClosed(session: Session) {
        mutex.withLock {
            if (this.session === session && _state.value.isActive()) fail(session.peer, "disconnected")
        }
    }

    /** User tapped Confirm. */
    suspend fun confirm() = mutex.withLock { confirmLocked() }

    /** User tapped Reject. */
    suspend fun reject() = mutex.withLock {
        sendReject("user")
        fail(session?.peer, "user")
    }

    private suspend fun confirmLocked() {
        val s = _state.value as? PairingState.ShowSas ?: return
        if (sentConfirm) return
        sentConfirm = true
        try {
            session?.send { seq -> Envelope(seq = seq, pair_confirm = PairConfirm()) }
        } catch (e: IOException) {
            fail(s.peer, "disconnected")
            return
        }
        _state.value = s.copy(weConfirmed = true)
        maybeComplete()
    }

    private suspend fun maybeComplete() {
        if (!sentConfirm || !receivedConfirm) return
        val s = session ?: return
        val peer = s.peer ?: return
        val cert = s.connection.peerCertificate ?: run {
            fail(peer, "no certificate")
            return
        }
        val record = TrustedDesktop(
            id = peer.deviceId,
            name = peer.name,
            kind = peer.kind.value,
            certPem = TrustedDesktop.pemOf(cert.encoded),
            pairedAt = System.currentTimeMillis(),
            lastAddresses = listOfNotNull(s.connection.remoteAddress?.let { "${it.address.hostAddress}:${it.port}" }),
            lastSeen = System.currentTimeMillis(),
        )
        trust.add(record)
        TLog.i(TAG, "paired with ${peer.name}")
        _state.value = PairingState.Completed(record)
        cleanup()
        // Features send DeviceInfo/Battery/notification snapshot here; keep that off the pairing mutex.
        scope.launch { s.markPaired(record) }
    }

    private fun begin(session: Session) {
        cleanup()
        this.session = session
        timeoutJob = scope.launch {
            delay(Protocol.PAIRING_TIMEOUT_MS)
            mutex.withLock {
                if (this@PairingManager.session === session && _state.value.isActive()) {
                    sendReject("timeout")
                    fail(session.peer, "timeout")
                }
            }
        }
    }

    private suspend fun sendReject(reason: String) {
        runCatching { session?.send { seq -> Envelope(seq = seq, pair_reject = PairReject(reason = reason)) } }
    }

    private fun fail(peer: PeerInfo?, reason: String) {
        TLog.w(TAG, "pairing failed: $reason")
        _state.value = PairingState.Failed(peer, reason)
        cleanup()
    }

    private fun cleanup() {
        timeoutJob?.cancel()
        timeoutJob = null
        session = null
        myNonce = null
        peerNonce = null
        sentConfirm = false
        receivedConfirm = false
    }

    private fun PairingState.isActive() = this is PairingState.AwaitingResponse || this is PairingState.ShowSas

    private companion object {
        const val TAG = "Pairing"
    }
}
