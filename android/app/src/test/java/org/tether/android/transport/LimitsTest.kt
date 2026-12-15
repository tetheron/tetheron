// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.tether.android.transport.UnpairedSessionTable.Admission

/** docs/reference/protocol.md "Limits before pairing". */
class LimitsTest {
    @Test
    fun `protocol constants match the table`() {
        assertEquals(32, Protocol.MAX_PENDING_CONNECTIONS)
        assertEquals(4, Protocol.MAX_PENDING_PER_ADDRESS)
        assertEquals(10_000L, Protocol.HANDSHAKE_TIMEOUT_MS)
        assertEquals(10_000L, Protocol.FIRST_FRAME_TIMEOUT_MS)
        assertEquals(8, Protocol.MAX_UNPAIRED_SESSIONS)
        assertEquals(2, Protocol.MAX_UNPAIRED_PER_ADDRESS)
        assertEquals(5, Protocol.PAIR_REQUESTS_PER_WINDOW)
        assertEquals(60_000L, Protocol.PAIR_REQUEST_WINDOW_MS)
        assertEquals(30_000L, Protocol.PAIR_COOLDOWN_MIN_MS)
        assertEquals(600_000L, Protocol.PAIR_COOLDOWN_MAX_MS)
        assertEquals(3_600_000L, Protocol.PAIR_COOLDOWN_FORGET_MS)
        assertTrue(Protocol.CAP_PAIR_COMMIT in Protocol.BASE_CAPABILITIES)
    }

    // ---- HandshakeGate ------------------------------------------------------------------

    @Test
    fun `four per address`() {
        val gate = HandshakeGate()
        repeat(4) { assertTrue(gate.tryEnter("10.0.0.1")) }
        assertFalse(gate.tryEnter("10.0.0.1"))
        assertTrue("another address is not affected", gate.tryEnter("10.0.0.2"))
        gate.leave("10.0.0.1")
        assertTrue(gate.tryEnter("10.0.0.1"))
    }

    @Test
    fun `thirty-two in total`() {
        val gate = HandshakeGate()
        for (i in 0 until 32) assertTrue(gate.tryEnter("10.0.1.$i"))
        assertFalse(gate.tryEnter("10.0.2.1"))
        assertEquals(32, gate.inFlight)
        gate.leave("10.0.1.0")
        assertTrue(gate.tryEnter("10.0.2.1"))
    }

    @Test
    fun `leaving frees the bookkeeping`() {
        val gate = HandshakeGate()
        repeat(1_000) { i ->
            assertTrue(gate.tryEnter("a$i"))
            gate.leave("a$i")
        }
        assertEquals(0, gate.inFlight)
        gate.leave("never-entered") // no effect
        assertEquals(0, gate.inFlight)
    }

    @Test
    fun `a trusted peer that left early does not hold a place for its streams`() {
        // What TetherEngine does: a trusted certificate leaves the gate when TLS is done.
        val gate = HandshakeGate()
        repeat(5) {
            assertTrue(gate.tryEnter("10.0.0.7"))
            gate.leave("10.0.0.7")
        }
        assertEquals(0, gate.inFlight)
    }

    // ---- Names from the network -----------------------------------------------------------

    @Test
    fun `names are stripped of control characters and capped`() {
        assertEquals("My PC", Protocol.cleanName("My PC"))
        assertEquals("My PC", Protocol.cleanName("  My\t\n PC \u0000"))
        assertEquals("ab", Protocol.cleanName("a\u0007\u001b\u007fb"))
        assertEquals("evil gpj.exe", Protocol.cleanName("evil \u202egpj.exe\u2066"))
        assertEquals("one two", Protocol.cleanName("one\r\n\u2028two"))
        assertEquals("Büro-PC 東京 💻", Protocol.cleanName("Büro-PC 東京 💻"))
        assertEquals("", Protocol.cleanName(null))
        assertEquals("", Protocol.cleanName("\n\u0000 \u200b"))
        assertEquals(64, Protocol.cleanName("x".repeat(5_000)).length)
        val emoji = Protocol.cleanName("💻".repeat(200))
        assertEquals(64, emoji.codePointCount(0, emoji.length))
        assertEquals("a lone surrogate is dropped", "ab", Protocol.cleanName("a\ud83db"))
    }

    // ---- UnpairedSessionTable -------------------------------------------------------------

    private val none: (String) -> Boolean = { false }

    @Test
    fun `eight sessions, then the oldest idle one is replaced`() {
        val t = UnpairedSessionTable<String>()
        for (i in 0 until 8) assertEquals(Admission.Admitted<String>(null), t.admit("s$i", "addr$i", none))
        assertEquals(Admission.Admitted("s0"), t.admit("s8", "addr8", none))
        assertEquals(8, t.size)
        assertEquals(Admission.Admitted("s1"), t.admit("s9", "addr9", none))
    }

    @Test
    fun `a session with a pairing in progress is not evicted`() {
        val t = UnpairedSessionTable<String>()
        for (i in 0 until 8) t.admit("s$i", "addr$i", none)
        val pairing = setOf("s0", "s1")
        assertEquals(Admission.Admitted("s2"), t.admit("new", "x", pairing::contains))
    }

    @Test
    fun `refused when every session is pairing`() {
        val t = UnpairedSessionTable<String>()
        for (i in 0 until 8) t.admit("s$i", "addr$i", none)
        assertEquals(Admission.Refused, t.admit("new", "x") { true })
        assertEquals(8, t.size)
    }

    @Test
    fun `two per address, the older idle one of that address is replaced`() {
        val t = UnpairedSessionTable<String>()
        t.admit("other", "10.0.0.9", none)
        t.admit("a", "10.0.0.1", none)
        t.admit("b", "10.0.0.1", none)
        assertEquals(Admission.Admitted("a"), t.admit("c", "10.0.0.1", none))
        assertEquals(3, t.size)
        // Both remaining ones of that address are pairing: refuse, and leave other addresses alone.
        assertEquals(Admission.Refused, t.admit("d", "10.0.0.1") { it == "b" || it == "c" })
        assertEquals(3, t.size)
    }

    @Test
    fun `removal frees a place and admitting twice is harmless`() {
        val t = UnpairedSessionTable<String>()
        t.admit("a", "h", none)
        t.admit("b", "h", none)
        assertEquals(Admission.Admitted<String>(null), t.admit("a", "h", none))
        t.remove("a")
        assertEquals(Admission.Admitted<String>(null), t.admit("c", "h", none))
        assertEquals(2, t.size)
    }
}
