// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.messages

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AddressesAndDiffTest {
    @Test
    fun `numbers lose formatting and keep the plus`() {
        assertEquals("+919900561736", Addresses.forWire("+91 99005 61736"))
        assertEquals("08448189591", Addresses.forWire("084-4818-9591"))
        assertEquals("+15550100", Addresses.forWire("+1 (555) 0100/TYPE=PLMN"))
        assertEquals("", Addresses.forWire("   "))
        assertEquals("", Addresses.forWire(null))
    }

    @Test
    fun `alphanumeric sender ids and emails are kept`() {
        assertEquals("JM-PHONPE-S", Addresses.forWire(" JM-PHONPE-S "))
        assertEquals("a@b.co", Addresses.forWire("a@b.co"))
        assertFalse(Addresses.looksNumeric("JM-PHONPE-S"))
        assertTrue(Addresses.looksNumeric("+1 555 0100"))
        assertTrue(Addresses.looksNumeric("*123#"))
    }

    @Test
    fun `same compares the significant tail`() {
        assertTrue(Addresses.same("+919900561736", "09900561736"))
        assertTrue(Addresses.same("9900561736", "+91 99005 61736"))
        assertFalse(Addresses.same("9900561736", "9900561737"))
        assertTrue(Addresses.same("jm-phonpe-s", "JM-PHONPE-S"))
        assertFalse(Addresses.same("12345", "+9112345")) // short codes never match by suffix
        assertFalse(Addresses.same("", "123"))
    }

    @Test
    fun `distinct drops the insert token and duplicates`() {
        assertEquals(listOf("+919900561736", "JM-PHONPE-S"), Addresses.distinct(listOf("+91 99005 61736", "insert-address-token", "919900561736", null, "JM-PHONPE-S", "")))
    }

    @Test
    fun `diff reports new, changed and deleted rows`() {
        val old = MessageDiff.Snapshot(
            sms = mapOf(1L to MessageDiff.Row(1, false, 10), 2L to MessageDiff.Row(2, true, 20)),
            mms = mapOf(7L to MessageDiff.Row(1, false, 30)),
        )
        val new = MessageDiff.Snapshot(
            sms = mapOf(1L to MessageDiff.Row(1, true, 10), 3L to MessageDiff.Row(1, false, 40)),
            mms = mapOf(7L to MessageDiff.Row(1, false, 30), 8L to MessageDiff.Row(2, true, 50)),
        )
        val changes = MessageDiff.diff(old, new)
        assertEquals(
            setOf("sms:1", "sms:3", "sms:2", "mms:8"),
            changes.map { it.id }.toSet(),
        )
        assertTrue(changes.any { it is MessageDiff.Change.Deleted && it.id == "sms:2" })
        assertTrue(changes.any { it is MessageDiff.Change.Upsert && it.id == "sms:1" && !it.mms })
        assertTrue(changes.any { it is MessageDiff.Change.Upsert && it.id == "mms:8" && it.mms && it.rawId == 8L })
        assertTrue(MessageDiff.diff(new, new).isEmpty())
    }

    @Test
    fun `ids parse and format`() {
        assertEquals(false to 42L, MessageDiff.parseId("sms:42"))
        assertEquals(true to 7L, MessageDiff.parseId("mms:7"))
        assertNull(MessageDiff.parseId("rcs:1"))
        assertNull(MessageDiff.parseId("sms:x"))
        assertEquals("sms:5", MessageDiff.smsId(5))
    }
}

class MessageDiffWindowTest {
    private fun row() = MessageDiff.Row(1, true, 1)

    @org.junit.Test
    fun `a row pushed out of a full window is not a deletion`() {
        val old = MessageDiff.Snapshot(sms = mapOf(10L to row(), 11L to row(), 12L to row()), mms = emptyMap(), smsWindowFull = true)
        // Window of 3 after message 13 arrived: 10 fell off the bottom.
        val new = MessageDiff.Snapshot(sms = mapOf(11L to row(), 12L to row(), 13L to MessageDiff.Row(1, false, 2)), mms = emptyMap(), smsWindowFull = true)
        val changes = MessageDiff.diff(old, new)
        org.junit.Assert.assertEquals(listOf("sms:13"), changes.map { it.id })
        org.junit.Assert.assertTrue(changes[0] is MessageDiff.Change.Upsert)
    }

    @org.junit.Test
    fun `a row missing inside a full window is a deletion`() {
        val old = MessageDiff.Snapshot(sms = mapOf(10L to row(), 11L to row(), 12L to row()), mms = emptyMap(), smsWindowFull = true)
        // 11 was deleted, so the window of 3 now reaches down to 9.
        val new = MessageDiff.Snapshot(sms = mapOf(9L to row(), 10L to row(), 12L to row()), mms = emptyMap(), smsWindowFull = true)
        val changes = MessageDiff.diff(old, new)
        org.junit.Assert.assertTrue(changes.any { it is MessageDiff.Change.Deleted && it.id == "sms:11" })
        org.junit.Assert.assertTrue("9 re-entering the window is reported as an upsert", changes.any { it is MessageDiff.Change.Upsert && it.id == "sms:9" })
    }

    @org.junit.Test
    fun `a non-full window reports every missing row as deleted`() {
        val old = MessageDiff.Snapshot(sms = mapOf(10L to row(), 11L to row(), 12L to row()), mms = emptyMap(), smsWindowFull = true)
        val small = MessageDiff.Snapshot(sms = mapOf(12L to row()), mms = emptyMap(), smsWindowFull = false)
        org.junit.Assert.assertEquals(2, MessageDiff.diff(old, small).count { it is MessageDiff.Change.Deleted })
    }
}
