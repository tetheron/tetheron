// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class HoldSetTest {
    private var now = 1_000_000L
    private val holds = HoldSet { now }

    @Test
    fun `local disconnect holds until cleared`() {
        holds.holdLocal("a")
        assertTrue(holds.isHeld("a"))
        assertEquals(HoldSource.LOCAL, holds.get("a")?.source)
        now += 3_600_000
        assertTrue("hold_seconds = 0 never expires on its own", holds.isHeld("a"))
        holds.clear("a")
        assertFalse(holds.isHeld("a"))
    }

    @Test
    fun `timed hold expires`() {
        holds.holdFromPeer("a", holdSeconds = 30, reason = "user")
        assertTrue(holds.isHeld("a"))
        now += 29_999
        assertTrue(holds.isHeld("a"))
        now += 1
        assertFalse(holds.isHeld("a"))
        assertNull(holds.get("a"))
        assertTrue(holds.heldIds().isEmpty())
    }

    @Test
    fun `peer hold records source and reason`() {
        holds.holdFromPeer("a", 0, "user")
        val h = holds.get("a")!!
        assertEquals(HoldSource.PEER, h.source)
        assertEquals("user", h.reason)
        assertFalse(h.liftOnDiscovery)
        assertEquals(0L, h.untilMs)
    }

    @Test
    fun `shutdown hold is lifted by discovery, user hold is not`() {
        holds.holdFromPeer("shut", 0, "shutdown")
        holds.holdFromPeer("user", 0, "user")
        holds.holdLocal("local")
        assertTrue(holds.get("shut")!!.liftOnDiscovery)
        holds.onDiscovered("shut")
        holds.onDiscovered("user")
        holds.onDiscovered("local")
        assertFalse(holds.isHeld("shut"))
        assertTrue(holds.isHeld("user"))
        assertTrue(holds.isHeld("local"))
    }

    @Test
    fun `shutdown ignores hold_seconds`() {
        holds.holdFromPeer("a", holdSeconds = 5, reason = "shutdown")
        now += 10_000
        assertTrue("shutdown holds last until discovery or a user action", holds.isHeld("a"))
    }

    @Test
    fun `clearAll and prune`() {
        holds.holdLocal("a")
        holds.holdFromPeer("b", 1, "user")
        now += 2_000
        holds.prune()
        assertEquals(setOf("a"), holds.holds.value.keys)
        holds.clearAll()
        assertTrue(holds.holds.value.isEmpty())
    }

    @Test
    fun `blank reason defaults to user`() {
        holds.holdFromPeer("a", 0, "")
        assertEquals("user", holds.get("a")?.reason)
    }
}
