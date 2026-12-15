// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.tether.android.features.calls.SimMapping.ActiveSim
import org.tether.android.features.calls.SimMapping.DialChoice

class SimMappingTest {
    private val twoSims = listOf(ActiveSim(1, "8949000000000000001"), ActiveSim(3, "8949000000000000002F"))

    // ---- phone account id -> subscription id ----------------------------------------------

    @Test
    fun `the platform's answer wins`() {
        assertEquals(7, SimMapping.subIdForAccount("8949000000000000001", 7, twoSims))
        assertEquals(0, SimMapping.subIdForAccount("x", 0, emptyList()))
    }

    @Test
    fun `account id that is the subscription id as text`() {
        assertEquals(3, SimMapping.subIdForAccount("3", null, twoSims))
        assertEquals(3, SimMapping.subIdForAccount("3", -1, twoSims))
    }

    @Test
    fun `account id that is the ICCID, with or without padding`() {
        assertEquals(1, SimMapping.subIdForAccount("8949000000000000001", null, twoSims))
        assertEquals(1, SimMapping.subIdForAccount("8949000000000000001F", null, twoSims))
        assertEquals(3, SimMapping.subIdForAccount("8949000000000000002", null, twoSims))
    }

    @Test
    fun `a subscription that is gone keeps its number, an unknown ICCID is unknown`() {
        assertEquals("old call log entry", 5, SimMapping.subIdForAccount("5", null, twoSims))
        assertEquals(-1, SimMapping.subIdForAccount("8949000000000000099", null, twoSims))
        assertEquals(-1, SimMapping.subIdForAccount("", null, twoSims))
        assertEquals(-1, SimMapping.subIdForAccount(null, null, twoSims))
        assertEquals(-1, SimMapping.subIdForAccount("E", null, emptyList()))
        assertEquals(-1, SimMapping.subIdForAccount("-4", null, emptyList()))
    }

    @Test
    fun `without READ_PHONE_STATE the list is empty and only numeric ids map`() {
        assertEquals(2, SimMapping.subIdForAccount("2", null, emptyList()))
        assertEquals(-1, SimMapping.subIdForAccount("8949000000000000001", null, emptyList()))
    }

    @Test
    fun `only firm answers are remembered`() {
        assertTrue(SimMapping.isFirmMapping("x", 4, emptyList()))
        assertTrue(SimMapping.isFirmMapping("3", null, twoSims))
        assertTrue(SimMapping.isFirmMapping("8949000000000000001", null, twoSims))
        assertFalse("a guess from the digits", SimMapping.isFirmMapping("5", null, twoSims))
        assertFalse(SimMapping.isFirmMapping("8949000000000000099", null, twoSims))
        assertFalse(SimMapping.isFirmMapping(null, null, twoSims))
    }

    // ---- DIAL ---------------------------------------------------------------------------

    @Test
    fun `dial with a chosen SIM uses the account that maps to it`() {
        assertEquals(DialChoice.Account(1), SimMapping.chooseForDial(3, listOf(1, 3), hasDefault = true))
        assertEquals(DialChoice.Account(0), SimMapping.chooseForDial(1, listOf(1, 3), hasDefault = false))
        assertEquals("eSIM beside a physical SIM", DialChoice.Account(1), SimMapping.chooseForDial(12, listOf(1, 12), hasDefault = true))
    }

    @Test
    fun `dial with a SIM the phone does not have is refused, never moved to another SIM`() {
        assertEquals(DialChoice.Refuse("unknown_sim"), SimMapping.chooseForDial(2, listOf(1, 3), hasDefault = true))
        assertEquals(DialChoice.Refuse("unknown_sim"), SimMapping.chooseForDial(2, emptyList(), hasDefault = false))
        assertEquals("accounts unreadable", DialChoice.Refuse("unknown_sim"), SimMapping.chooseForDial(2, null, hasDefault = true))
        assertEquals("0 is a subscription id, not 'default'", DialChoice.Refuse("unknown_sim"), SimMapping.chooseForDial(0, listOf(1, 3), hasDefault = true))
    }

    @Test
    fun `dial with the default SIM`() {
        assertEquals(DialChoice.TelecomDefault, SimMapping.chooseForDial(-1, listOf(1, 3), hasDefault = true))
        assertEquals("one SIM needs no default", DialChoice.TelecomDefault, SimMapping.chooseForDial(-1, listOf(1), hasDefault = false))
        assertEquals("no SIM: Telecom reports the failure", DialChoice.TelecomDefault, SimMapping.chooseForDial(-1, emptyList(), hasDefault = false))
        assertEquals("no READ_PHONE_STATE", DialChoice.TelecomDefault, SimMapping.chooseForDial(-1, null, hasDefault = false))
    }

    @Test
    fun `dial without a SIM on a phone that asks every time is refused with choose_sim`() {
        assertEquals(DialChoice.Refuse("choose_sim"), SimMapping.chooseForDial(-1, listOf(1, 3), hasDefault = false))
    }

    // ---- SimInfo.display_name ---------------------------------------------------------------

    @Test
    fun `display name falls back to the carrier, then to the slot`() {
        val slot: (Int) -> String = { "SIM $it" }
        assertEquals("Work", SimMapping.displayName(" Work ", "Vodafone", 0, slot))
        assertEquals("Vodafone", SimMapping.displayName("", "Vodafone", 0, slot))
        assertEquals("SIM 2", SimMapping.displayName(null, " ", 1, slot))
        assertEquals("SIM 1", SimMapping.displayName(null, null, -1, slot))
    }
}
