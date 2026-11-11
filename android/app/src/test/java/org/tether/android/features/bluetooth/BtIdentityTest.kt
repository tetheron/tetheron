// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.bluetooth

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BtIdentityTest {
    private val pc = "AA:BB:CC:DD:EE:01"
    private val on = AdapterSnapshot(present = true, enabled = true, name = "Galaxy A55", bonded = setOf(pc), hfpConnected = emptySet())

    @Test
    fun `mac is never sent and peer mac is normalised`() {
        val id = BtIdentityModel.identity(on, "aa:bb:cc:dd:ee:01")
        assertEquals("", id.mac)
        assertEquals("Galaxy A55", id.name)
        assertTrue(id.enabled)
        assertTrue(id.bonded_to_peer)
        assertFalse(id.hfp_connected)
    }

    @Test
    fun `hfp needs a bond and the peer link`() {
        assertTrue(BtIdentityModel.identity(on.copy(hfpConnected = setOf(pc)), pc).hfp_connected)
        assertFalse(BtIdentityModel.identity(on.copy(hfpConnected = setOf("11:22:33:44:55:66")), pc).hfp_connected)
        assertFalse("unknown peer mac", BtIdentityModel.identity(on.copy(hfpConnected = setOf(pc)), null).hfp_connected)
        assertFalse(BtIdentityModel.identity(on.copy(enabled = false, hfpConnected = setOf(pc)), pc).hfp_connected)
    }

    @Test
    fun `no adapter or no permission reports nothing`() {
        val id = BtIdentityModel.identity(AdapterSnapshot.NONE, pc)
        assertEquals("", id.name)
        assertFalse(id.enabled)
        assertFalse(id.bonded_to_peer)
    }

    @Test
    fun `placeholder and malformed macs are rejected`() {
        assertNull(BtIdentityModel.normalizeMac("02:00:00:00:00:00"))
        assertNull(BtIdentityModel.normalizeMac(""))
        assertNull(BtIdentityModel.normalizeMac("AA:BB:CC"))
        assertNull(BtIdentityModel.normalizeMac("../../etc"))
        assertEquals(pc, BtIdentityModel.normalizeMac(" aa:bb:cc:dd:ee:01 "))
    }

    @Test
    fun `differ sends only changes per peer`() {
        val d = BtIdentityDiffer()
        val a = BtIdentityModel.identity(on, pc)
        assertTrue(d.offer("p1", a))
        assertFalse(d.offer("p1", a))
        assertTrue("other peer is independent", d.offer("p2", a))
        val b = BtIdentityModel.identity(on.copy(hfpConnected = setOf(pc)), pc)
        assertTrue(d.offer("p1", b))
        assertFalse(d.offer("p1", b))
        d.forget("p1")
        assertTrue("re-sent after reconnect", d.offer("p1", b))
    }
}
