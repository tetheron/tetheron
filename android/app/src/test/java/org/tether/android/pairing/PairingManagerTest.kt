// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.pairing

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import okio.ByteString
import okio.ByteString.Companion.toByteString
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.tether.android.core.TrustedDesktop
import org.tether.android.core.TrustedDesktopStore
import org.tether.android.core.hexToBytes
import org.tether.android.transport.PeerInfo
import org.tether.android.transport.Protocol
import org.tether.proto.v1.DeviceKind
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.PairReject
import org.tether.proto.v1.PairRequest
import org.tether.proto.v1.PairResponse
import org.tether.proto.v1.PairReveal
import java.io.IOException

/** Both roles of docs/reference/protocol.md "Pairing" (ADR-0020), against a fake session. */
class PairingManagerTest {
    @get:Rule val tmp = TemporaryFolder()
    private val ioScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @After fun tearDown() = ioScope.cancel()

    // Vectors of protocol.md: fp1 < fp2.
    private val fp1 = "5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915"
    private val fp2 = "ad75ecdda3a53bf1323b6f6ab6c3ba3c74acf0effb7fc6402e521ab36868a837"
    private val nonce1 = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f".hexToBytes()
    private val nonce2 = "202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f".hexToBytes()

    private class FakeLink(
        deviceId: String,
        capabilities: Set<String> = setOf(Protocol.CAP_PAIR_COMMIT),
        override val remoteHost: String? = "192.168.1.20",
    ) : PairingLink {
        override var peer: PeerInfo? = PeerInfo(deviceId, "desk", DeviceKind.DEVICE_KIND_DESKTOP, capabilities, "0.6.0")
        override val remoteEndpoint: String? get() = remoteHost?.let { "$it:7360" }
        override val peerCertificateDer: ByteArray? = byteArrayOf(1, 2, 3)
        val sent = ArrayList<Envelope>()
        var closed: String? = null
        var trustedFrames = false
        var paired: TrustedDesktop? = null
        var failSends = false
        override suspend fun send(build: (seq: Long) -> Envelope) {
            if (failSends || closed != null) throw IOException("closed")
            sent += build(sent.size + 1L)
        }
        override fun closeLink(reason: String) { closed = reason }
        override fun allowTrustedFrames() { trustedFrames = true }
        override suspend fun markPaired(record: TrustedDesktop) { paired = record }

        val rejects: List<String> get() = sent.mapNotNull { it.pair_reject?.reason }
        fun last(): Envelope = sent.last()
    }

    private class Fixture(val manager: PairingManager, val trust: TrustedDesktopStore, val prompts: MutableList<String>)

    private fun TestScope.fixture(localId: String): Fixture {
        val trust = TrustedDesktopStore(tmp.newFile("trust-${System.nanoTime()}.json").also { it.delete() }, ioScope)
        val prompts = ArrayList<String>()
        val manager = PairingManager(
            localDeviceId = { localId },
            trust = trust,
            scope = backgroundScope,
            onInboundRequest = { prompts += it.deviceId },
            now = { currentTime },
        )
        return Fixture(manager, trust, prompts)
    }

    private fun commitRequest(initiator: String, nonce: ByteArray) =
        PairRequest(commitment = Sas.commitment(initiator, nonce).toByteString())

    private val PairingManager.sas get() = state.value as PairingState.ShowSas
    private val PairingManager.failed get() = state.value as PairingState.Failed

    // ---- Phone initiates ------------------------------------------------------------------

    @Test
    fun `initiator commits, reveals after the response, then shows the code`() = runTest {
        val f = fixture(fp1)
        val link = FakeLink(fp2)
        f.manager.start(link)

        val req = link.sent.single().pair_request!!
        assertEquals("nonce stays secret until the reveal", ByteString.EMPTY, req.nonce)
        assertEquals(ByteString.EMPTY, req.qr_proof)
        assertEquals(32, req.commitment.size)
        assertTrue(f.manager.state.value is PairingState.AwaitingResponse)
        assertTrue(f.manager.isPairingOn(link))

        f.manager.onPairResponse(link, PairResponse(nonce = nonce2.toByteString()))
        assertEquals(2, link.sent.size)
        val revealed = link.last().pair_reveal!!.nonce.toByteArray()
        assertArrayEquals("the reveal opens the commitment", Sas.commitment(fp1, revealed), req.commitment.toByteArray())
        assertEquals(Sas.compute(fp1, revealed, fp2, nonce2), f.manager.sas.sas)
        assertFalse(f.manager.sas.inbound)
        assertEquals(60_000L, f.manager.sas.deadlineMs)

        f.manager.confirm()
        assertNotNull(link.last().pair_confirm)
        assertTrue(f.manager.sas.weConfirmed)
        f.manager.onPairConfirm(link)
        assertTrue(f.manager.state.value is PairingState.Completed)
        assertEquals(fp2, f.trust.get(fp2)?.id)
        assertEquals(listOf("192.168.1.20:7360"), f.trust.get(fp2)?.lastAddresses)
        assertTrue("frame limit lifted at once", link.trustedFrames)
        runCurrent()
        assertEquals(fp2, link.paired?.id)
        assertTrue("the user started it: no notification", f.prompts.isEmpty())
    }

    @Test
    fun `peer without pair_commit fails locally with upgrade and sends nothing`() = runTest {
        val f = fixture(fp1)
        val link = FakeLink(fp2, capabilities = setOf("battery"))
        f.manager.start(link)
        assertTrue(link.sent.isEmpty())
        assertEquals(PairingReason.UPGRADE, f.manager.failed.reason)
        assertFalse("found on this phone, not sent by the PC", f.manager.failed.fromPeer)
        assertFalse(f.manager.isPairingOn(link))
    }

    @Test
    fun `initiator ignores a confirm that arrives before the response`() = runTest {
        val f = fixture(fp1)
        val link = FakeLink(fp2)
        f.manager.start(link)
        f.manager.onPairConfirm(link)
        f.manager.onPairResponse(link, PairResponse(nonce = nonce2.toByteString()))
        assertFalse(f.manager.sas.peerConfirmed)
        f.manager.confirm()
        assertTrue("not paired on the early confirm", f.manager.state.value is PairingState.ShowSas)
        assertNull(f.trust.get(fp2))
    }

    @Test
    fun `code pairing never auto-confirms on qr_accepted`() = runTest {
        val f = fixture(fp1)
        val link = FakeLink(fp2)
        f.manager.start(link)
        f.manager.onPairResponse(link, PairResponse(nonce = nonce2.toByteString(), qr_accepted = true))
        f.manager.onPairConfirm(link)
        assertFalse(f.manager.sas.weConfirmed)
        assertTrue(link.sent.none { it.pair_confirm != null })
        assertNull(f.trust.get(fp2))
    }

    @Test
    fun `initiator rejects a response with a short nonce and reveals nothing`() = runTest {
        val f = fixture(fp1)
        val link = FakeLink(fp2)
        f.manager.start(link)
        f.manager.onPairResponse(link, PairResponse(nonce = ByteArray(16).toByteString()))
        assertEquals(PairingReason.PROTOCOL, f.manager.failed.reason)
        assertTrue(link.sent.none { it.pair_reveal != null })
    }

    @Test
    fun `reject from the PC carries its reason`() = runTest {
        val f = fixture(fp1)
        for (reason in listOf("rate", "upgrade", "busy", "user", "timeout", "mismatch")) {
            val link = FakeLink(fp2)
            f.manager.reset()
            f.manager.start(link)
            f.manager.onPairReject(link, PairReject(reason = reason))
            assertEquals(reason, f.manager.failed.reason)
            assertTrue(f.manager.failed.fromPeer)
        }
    }

    @Test
    fun `initiator times out 60 s after its request`() = runTest {
        val f = fixture(fp1)
        val link = FakeLink(fp2)
        f.manager.start(link)
        f.manager.onPairResponse(link, PairResponse(nonce = nonce2.toByteString()))
        advanceTimeBy(59_999)
        assertTrue(f.manager.state.value is PairingState.ShowSas)
        advanceTimeBy(2)
        assertEquals(PairingReason.TIMEOUT, f.manager.failed.reason)
        assertEquals(listOf("timeout"), link.rejects)
    }

    // ---- QR (unchanged frames) -------------------------------------------------------------

    @Test
    fun `qr path sends nonce and proof, no commitment, no reveal, even to an old PC`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1, capabilities = emptySet())
        val secret = "000102030405060708090a0b0c0d0e0f".hexToBytes()
        f.manager.start(link, QrPairing(deviceId = fp1, name = "desk", addresses = emptyList(), secret = secret, version = 1))
        val req = link.sent.single().pair_request!!
        assertEquals(32, req.nonce.size)
        assertEquals(ByteString.EMPTY, req.commitment)
        assertArrayEquals(Sas.qrProof(secret, fp2), req.qr_proof.toByteArray())

        f.manager.onPairResponse(link, PairResponse(nonce = nonce1.toByteString(), qr_accepted = true))
        assertTrue(link.sent.none { it.pair_reveal != null })
        assertNotNull("auto-confirm", link.last().pair_confirm)
        f.manager.onPairConfirm(link)
        assertTrue(f.manager.state.value is PairingState.Completed)
    }

    @Test
    fun `qr path fails when the PC does not accept the proof`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.start(link, QrPairing(deviceId = fp1, name = "desk", addresses = emptyList(), secret = ByteArray(16), version = 1))
        f.manager.onPairResponse(link, PairResponse(nonce = nonce1.toByteString(), qr_accepted = false))
        assertEquals(PairingReason.MISMATCH, f.manager.failed.reason)
        assertTrue(f.manager.failed.qr)
        assertTrue(link.sent.none { it.pair_confirm != null })
    }

    @Test
    fun `qr code for another PC is refused before anything is sent`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.start(link, QrPairing(deviceId = "00".repeat(32), name = "desk", addresses = emptyList(), secret = ByteArray(16), version = 1))
        assertEquals(PairingReason.IDENTITY, f.manager.failed.reason)
        assertTrue(link.sent.isEmpty())
        assertNotNull(link.closed)
    }

    // ---- PC initiates -----------------------------------------------------------------------

    @Test
    fun `responder answers with its nonce, shows nothing, then shows the code after a valid reveal`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))

        val res = link.sent.single().pair_response!!
        assertEquals(32, res.nonce.size)
        assertFalse(res.qr_accepted)
        assertTrue("no code yet", f.manager.state.value is PairingState.AwaitingReveal)
        assertTrue("no prompt yet", f.prompts.isEmpty())

        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        assertEquals(Sas.compute(fp1, nonce1, fp2, res.nonce.toByteArray()), f.manager.sas.sas)
        assertTrue(f.manager.sas.inbound)
        assertEquals(listOf(fp1), f.prompts)
        assertEquals("nothing sent on a valid reveal", 1, link.sent.size)

        f.manager.onPairConfirm(link)
        assertTrue(f.manager.sas.peerConfirmed)
        f.manager.confirm()
        assertTrue(f.manager.state.value is PairingState.Completed)
        assertNotNull(f.trust.get(fp1))
    }

    @Test
    fun `responder shows the spec vector when both nonces are the spec's`() {
        // The manager draws its own nonce; the arithmetic it uses is pinned here.
        assertEquals("574987", Sas.compute(fp2, nonce2, fp1, nonce1))
        assertArrayEquals(
            "66a4afea77ccb7ea321fc850087c37d356be3802a57f8c885fbdceb0cdb5670d".hexToBytes(),
            commitRequest(fp1, nonce1).commitment.toByteArray(),
        )
    }

    @Test
    fun `wrong reveal is rejected with mismatch, closes the session and shows nothing`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onPairReveal(link, PairReveal(nonce = nonce2.toByteString()))
        assertEquals(listOf("mismatch"), link.rejects)
        assertNotNull(link.closed)
        assertEquals(PairingState.Idle, f.manager.state.value)
        assertTrue(f.prompts.isEmpty())

        // Counts like a rejection: the next request from there waits.
        val again = FakeLink(fp1)
        f.manager.onPairRequest(again, commitRequest(fp1, nonce1))
        assertEquals(listOf("rate"), again.rejects)
        assertTrue(again.sent.none { it.pair_response != null })
    }

    @Test
    fun `reveal for someone else's device id or of the wrong length does not open the commitment`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        // Commitment computed over another device id.
        f.manager.onPairRequest(link, commitRequest("00".repeat(32), nonce1))
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        assertEquals(listOf("mismatch"), link.rejects)

        val g = fixture(fp2)
        val short = FakeLink(fp1)
        g.manager.onPairRequest(short, commitRequest(fp1, nonce1))
        g.manager.onPairReveal(short, PairReveal(nonce = nonce1.copyOf(31).toByteString()))
        assertEquals(listOf("mismatch"), short.rejects)
        assertTrue(g.prompts.isEmpty())
    }

    @Test
    fun `request without a commitment gets upgrade`() = runTest {
        val f = fixture(fp2)
        val old = FakeLink(fp1)
        f.manager.onPairRequest(old, PairRequest(nonce = nonce1.toByteString()))
        assertEquals(listOf("upgrade"), old.rejects)
        assertEquals(1, old.sent.size)
        assertEquals(PairingState.Idle, f.manager.state.value)

        // The phone issues no QR secrets: a proof does not help.
        val qr = FakeLink(fp1, remoteHost = "192.168.1.21")
        f.manager.onPairRequest(qr, PairRequest(nonce = nonce1.toByteString(), qr_proof = ByteArray(32).toByteString()))
        assertEquals(listOf("upgrade"), qr.rejects)

        val short = FakeLink(fp1, remoteHost = "192.168.1.22")
        f.manager.onPairRequest(short, PairRequest(commitment = ByteArray(31).toByteString()))
        assertEquals(listOf("upgrade"), short.rejects)
        assertTrue(f.prompts.isEmpty())
        assertNull(old.closed)
    }

    @Test
    fun `responder ignores a confirm that arrives before the reveal`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onPairConfirm(link)
        f.manager.confirm() // nothing to confirm yet either
        assertTrue(f.manager.state.value is PairingState.AwaitingReveal)
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        assertFalse(f.manager.sas.peerConfirmed)
        f.manager.confirm()
        assertTrue("the early confirm did not count", f.manager.state.value is PairingState.ShowSas)
        assertNull(f.trust.get(fp1))
    }

    @Test
    fun `second reveal and stray reveal are ignored`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString())) // no request pending
        assertEquals(PairingState.Idle, f.manager.state.value)
        assertTrue(link.sent.isEmpty())

        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        val shown = f.manager.sas
        f.manager.onPairReveal(link, PairReveal(nonce = nonce2.toByteString()))
        assertEquals(shown, f.manager.state.value)
        assertTrue(link.rejects.isEmpty())
        assertNull(link.closed)
        assertEquals(1, f.prompts.size)

        // A reveal on another session does not touch the one in progress.
        f.manager.onPairReveal(FakeLink(fp1), PairReveal(nonce = nonce2.toByteString()))
        assertEquals(shown, f.manager.state.value)
    }

    @Test
    fun `second request while one is on screen gets busy`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        val other = FakeLink("11".repeat(32), remoteHost = "192.168.1.30")
        f.manager.onPairRequest(other, commitRequest("11".repeat(32), nonce2))
        assertEquals(listOf("busy"), other.rejects)
        assertTrue(f.manager.isPairingOn(link))
        assertFalse(f.manager.isPairingOn(other))
        assertEquals(1, f.prompts.size)
    }

    @Test
    fun `user reject starts the cooldown and requests during it get rate without a prompt`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        f.manager.reject()
        assertEquals(listOf("user"), link.rejects)
        f.manager.reset()

        advanceTimeBy(29_000)
        val again = FakeLink(fp1)
        f.manager.onPairRequest(again, commitRequest(fp1, nonce1))
        assertEquals(listOf("rate"), again.rejects)
        assertEquals(PairingState.Idle, f.manager.state.value)
        assertEquals("one prompt so far", 1, f.prompts.size)

        // Same device from another address is still waiting; another device elsewhere is not.
        val moved = FakeLink(fp1, remoteHost = "192.168.1.99")
        f.manager.onPairRequest(moved, commitRequest(fp1, nonce1))
        assertEquals(listOf("rate"), moved.rejects)

        advanceTimeBy(1_001)
        val later = FakeLink(fp1)
        f.manager.onPairRequest(later, commitRequest(fp1, nonce1))
        assertNotNull(later.sent.single().pair_response)
    }

    @Test
    fun `pairing the phone's user starts is not limited by the cooldown`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        f.manager.reject()
        f.manager.reset()
        val mine = FakeLink(fp1)
        f.manager.start(mine)
        assertNotNull(mine.sent.single().pair_request)
        assertTrue(f.manager.state.value is PairingState.AwaitingResponse)
    }

    @Test
    fun `completed pairing clears the cooldown`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        f.manager.reject()
        f.manager.reset()
        // The user pairs from the phone instead.
        val mine = FakeLink(fp1)
        f.manager.start(mine)
        f.manager.onPairResponse(mine, PairResponse(nonce = nonce1.toByteString()))
        f.manager.confirm()
        f.manager.onPairConfirm(mine)
        assertTrue(f.manager.state.value is PairingState.Completed)
        f.manager.reset()
        val again = FakeLink(fp1)
        f.manager.onPairRequest(again, commitRequest(fp1, nonce1))
        assertNotNull("no rate reject after a completed pairing", again.sent.single().pair_response)
    }

    @Test
    fun `sixth request in a minute from one address gets rate`() = runTest {
        val f = fixture(fp2)
        repeat(5) { i ->
            val id = "%064x".format(i + 1)
            val link = FakeLink(id)
            f.manager.onPairRequest(link, PairRequest()) // old-style: answered, no state
            assertEquals(listOf("upgrade"), link.rejects)
        }
        val sixth = FakeLink("%064x".format(99))
        f.manager.onPairRequest(sixth, commitRequest(sixth.peer!!.deviceId, nonce1))
        assertEquals(listOf("rate"), sixth.rejects)
    }

    @Test
    fun `a request that never reveals frees the slot after 10 s and counts as a failure`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        advanceTimeBy(9_999)
        assertTrue(f.manager.state.value is PairingState.AwaitingReveal)
        advanceTimeBy(2)
        assertEquals(PairingState.Idle, f.manager.state.value)
        assertEquals(listOf("timeout"), link.rejects)
        assertTrue(f.prompts.isEmpty())
        val again = FakeLink(fp1)
        f.manager.onPairRequest(again, commitRequest(fp1, nonce1))
        assertEquals(listOf("rate"), again.rejects)
        // The old timer does not come back for a later pairing.
        advanceTimeBy(120_000)
        assertEquals(PairingState.Idle, f.manager.state.value)
    }

    @Test
    fun `unanswered prompt times out 60 s after the request and starts the cooldown`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        advanceTimeBy(5_000)
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        assertEquals("deadline counts from the request", 60_000L, f.manager.sas.deadlineMs)
        advanceTimeBy(54_999)
        assertTrue(f.manager.state.value is PairingState.ShowSas)
        advanceTimeBy(2)
        assertEquals(PairingReason.TIMEOUT, f.manager.failed.reason)
        assertEquals(listOf("timeout"), link.rejects)
        f.manager.reset()
        val again = FakeLink(fp1)
        f.manager.onPairRequest(again, commitRequest(fp1, nonce1))
        assertEquals(listOf("rate"), again.rejects)
    }

    @Test
    fun `requester disconnecting before the reveal shows nothing but counts as rejected`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onSessionClosed(link)
        assertEquals(PairingState.Idle, f.manager.state.value)
        assertTrue(f.prompts.isEmpty())
        val again = FakeLink(fp1)
        f.manager.onPairRequest(again, commitRequest(fp1, nonce1))
        assertEquals(listOf("rate"), again.rejects)
    }

    @Test
    fun `requester disconnecting with the prompt on screen counts as rejected`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        f.manager.onSessionClosed(link)
        assertEquals(PairingReason.DISCONNECTED, f.manager.failed.reason)
        f.manager.reset()
        val again = FakeLink(fp1)
        f.manager.onPairRequest(again, commitRequest(fp1, nonce1))
        assertEquals(listOf("rate"), again.rejects)
        assertEquals("raise, drop, repeat gives one prompt", 1, f.prompts.size)
    }

    @Test
    fun `requester rejecting its own answered request counts as rejected`() = runTest {
        val f = fixture(fp2)
        val link = FakeLink(fp1)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        f.manager.onPairReject(link, PairReject(reason = "user"))
        assertTrue(f.manager.failed.fromPeer)
        f.manager.reset()
        val again = FakeLink(fp1)
        f.manager.onPairRequest(again, commitRequest(fp1, nonce1))
        assertEquals(listOf("rate"), again.rejects)
        advanceTimeBy(30_001)
        val later = FakeLink(fp1)
        f.manager.onPairRequest(later, commitRequest(fp1, nonce1))
        assertNotNull(later.sent.single().pair_response)
    }

    @Test
    fun `requests answered with upgrade or busy, and sessions that never asked, do not count`() = runTest {
        val f = fixture(fp2)
        val old = FakeLink(fp1)
        f.manager.onPairRequest(old, PairRequest(nonce = nonce1.toByteString()))
        f.manager.onSessionClosed(old)
        assertEquals(listOf("upgrade"), old.rejects)
        val idle = FakeLink(fp1)
        f.manager.onSessionClosed(idle)
        f.manager.onPairReject(idle, PairReject(reason = "user"))
        val ok = FakeLink(fp1)
        f.manager.onPairRequest(ok, commitRequest(fp1, nonce1))
        assertNotNull("no waiting time so far", ok.sent.single().pair_response)
        // The slot is held from PairRequest: a second requester gets busy, and its leaving costs it nothing.
        val second = FakeLink("11".repeat(32), remoteHost = "192.168.1.31")
        f.manager.onPairRequest(second, commitRequest("11".repeat(32), nonce2))
        assertEquals(listOf("busy"), second.rejects)
        f.manager.onSessionClosed(second)
        assertTrue(f.manager.isPairingOn(ok))
    }

    @Test
    fun `a pairing the phone's user started is not counted when the PC drops it`() = runTest {
        val f = fixture(fp2) // larger id: gives way and acts as responder
        val link = FakeLink(fp1)
        f.manager.start(link)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        f.manager.onSessionClosed(link)
        assertEquals(PairingReason.DISCONNECTED, f.manager.failed.reason)
        f.manager.reset()
        val again = FakeLink(fp1)
        f.manager.onPairRequest(again, commitRequest(fp1, nonce1))
        assertNotNull(again.sent.single().pair_response)
    }

    @Test
    fun `the user's own pairing replaces an inbound request that has shown nothing`() = runTest {
        val f = fixture(fp2)
        val stranger = FakeLink("11".repeat(32), remoteHost = "192.168.1.66")
        f.manager.onPairRequest(stranger, commitRequest("11".repeat(32), nonce2))
        val mine = FakeLink(fp1)
        f.manager.start(mine)
        assertEquals(listOf("busy"), stranger.rejects)
        assertTrue(f.manager.isPairingOn(mine))
        assertNotNull(mine.sent.single().pair_request)
        // The stranger's reveal now finds no pending request.
        f.manager.onPairReveal(stranger, PairReveal(nonce = nonce2.toByteString()))
        assertTrue(f.manager.state.value is PairingState.AwaitingResponse)
    }

    // ---- Both at once -------------------------------------------------------------------------

    @Test
    fun `simultaneous requests - the smaller id's request stands`() = runTest {
        val f = fixture(fp1) // we are the smaller id
        val link = FakeLink(fp2)
        f.manager.start(link)
        f.manager.onPairRequest(link, commitRequest(fp2, nonce2))
        assertEquals("theirs is ignored", 1, link.sent.size)
        assertTrue(f.manager.state.value is PairingState.AwaitingResponse)
        f.manager.onPairResponse(link, PairResponse(nonce = nonce2.toByteString()))
        assertNotNull(link.last().pair_reveal)
    }

    @Test
    fun `simultaneous requests - the larger id becomes responder`() = runTest {
        val f = fixture(fp2) // we are the larger id
        val link = FakeLink(fp1)
        f.manager.start(link)
        f.manager.onPairRequest(link, commitRequest(fp1, nonce1))
        val res = link.last().pair_response!!
        assertTrue(f.manager.state.value is PairingState.AwaitingReveal)
        // A late response to our own dropped request is ignored.
        f.manager.onPairResponse(link, PairResponse(nonce = nonce1.toByteString()))
        assertTrue(link.sent.none { it.pair_reveal != null })
        f.manager.onPairReveal(link, PairReveal(nonce = nonce1.toByteString()))
        assertEquals(Sas.compute(fp1, nonce1, fp2, res.nonce.toByteArray()), f.manager.sas.sas)
        assertTrue(f.manager.sas.inbound)
    }

    @Test
    fun `lost connection while sending fails cleanly`() = runTest {
        val f = fixture(fp1)
        val link = FakeLink(fp2).apply { failSends = true }
        f.manager.start(link)
        assertEquals(PairingReason.DISCONNECTED, f.manager.failed.reason)
        assertFalse(f.manager.isPairingOn(link))
    }
}
