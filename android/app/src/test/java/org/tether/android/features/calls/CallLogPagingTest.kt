// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.tether.proto.v1.CallLogEntry
import org.tether.proto.v1.CallLogType

class CallLogPagingTest {
    @Test
    fun `limit is capped at 500 and 0 means the cap`() {
        assertEquals(500, CallLogPaging.clampLimit(0))
        assertEquals(500, CallLogPaging.clampLimit(10_000))
        assertEquals(500, CallLogPaging.clampLimit(-3))
        assertEquals(20, CallLogPaging.clampLimit(20))
    }

    @Test
    fun `unbounded query has no selection and fetches one extra row`() {
        val q = CallLogPaging.query(0, 0, 50)
        assertNull(q.selection)
        assertNull(q.args)
        assertEquals(50, q.limit)
        assertEquals(51, q.fetch)
    }

    @Test
    fun `before is inclusive and combines with since`() {
        val q = CallLogPaging.query(sinceMs = 1_000, beforeMs = 5_000, requestedLimit = 0)
        assertEquals("date >= ? AND date <= ?", q.selection)
        assertArrayEquals(arrayOf("1000", "5000"), q.args)
        assertEquals(CallLogPaging.MAX + 1, q.fetch)
        assertEquals("date <= ?", CallLogPaging.query(0, 7, 1).selection)
    }

    private fun entry(id: Int) = CallLogEntry(id = id.toString(), date_ms = 10_000L - id)

    @Test
    fun `more is set only when an extra row exists`() {
        val rows = (1..11).map { entry(it) }
        val page = CallLogPaging.page(rows, 10)
        assertEquals(10, page.entries.size)
        assertTrue(page.more)
        assertEquals("1", page.entries.first().id)
        val last = CallLogPaging.page(rows.take(10), 10)
        assertFalse(last.more)
        assertEquals(10, last.entries.size)
        assertFalse(CallLogPaging.page(emptyList(), 10).more)
    }

    @Test
    fun `provider types map to wire types`() {
        assertEquals(CallLogType.CALL_LOG_TYPE_INCOMING, CallLogPaging.type(android.provider.CallLog.Calls.INCOMING_TYPE))
        assertEquals(CallLogType.CALL_LOG_TYPE_OUTGOING, CallLogPaging.type(android.provider.CallLog.Calls.OUTGOING_TYPE))
        assertEquals(CallLogType.CALL_LOG_TYPE_MISSED, CallLogPaging.type(android.provider.CallLog.Calls.MISSED_TYPE))
        assertEquals(CallLogType.CALL_LOG_TYPE_VOICEMAIL, CallLogPaging.type(android.provider.CallLog.Calls.VOICEMAIL_TYPE))
        assertEquals(CallLogType.CALL_LOG_TYPE_REJECTED, CallLogPaging.type(android.provider.CallLog.Calls.REJECTED_TYPE))
        assertEquals(CallLogType.CALL_LOG_TYPE_BLOCKED, CallLogPaging.type(android.provider.CallLog.Calls.BLOCKED_TYPE))
        assertEquals(CallLogType.CALL_LOG_TYPE_INCOMING, CallLogPaging.type(android.provider.CallLog.Calls.ANSWERED_EXTERNALLY_TYPE))
        assertEquals(CallLogType.CALL_LOG_TYPE_UNSPECIFIED, CallLogPaging.type(1000))
    }
}
