// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

import android.content.Context
import android.provider.CallLog
import org.tether.android.core.TLog
import org.tether.proto.v1.CallLogEntry
import org.tether.proto.v1.CallLogType

/**
 * Reads `CallLog.Calls` (docs/reference/protocol.md "Call log"). Newest first; `before_ms` inclusive.
 * Names come from the provider's cached name, else a contact lookup. Blocking; call on
 * Dispatchers.IO. A revoked READ_CALL_LOG yields an empty page, never an exception.
 */
class CallLogRepository(
    private val context: Context,
    private val subIds: SubIds,
    private val lookup: CallerLookup,
) {
    data class Page(val entries: List<CallLogEntry>, val more: Boolean)

    fun page(sinceMs: Long, beforeMs: Long, limit: Int): Page {
        val q = CallLogPaging.query(sinceMs, beforeMs, limit)
        val rows = query(q.selection, q.args, q.fetch)
        return CallLogPaging.page(rows, q.limit)
    }

    /** Entries with `_ID > afterId`, newest first (for CallLogChanged). */
    fun newerThan(afterId: Long, max: Int = 50): List<CallLogEntry> =
        query("${CallLog.Calls._ID} > ?", arrayOf(afterId.toString()), max)

    /** Highest `_ID` currently in the log, or -1. */
    fun maxId(): Long = try {
        context.contentResolver.query(
            CallLog.Calls.CONTENT_URI.buildUpon().appendQueryParameter(CallLog.Calls.LIMIT_PARAM_KEY, "1").build(),
            arrayOf(CallLog.Calls._ID), null, null, "${CallLog.Calls._ID} DESC",
        )?.use { c -> if (c.moveToFirst()) c.getLong(0) else -1L } ?: -1L
    } catch (e: SecurityException) {
        -1L
    } catch (e: Exception) {
        TLog.w(TAG, "call log max id failed: ${e.message}")
        -1L
    }

    private fun query(selection: String?, args: Array<String>?, fetch: Int): List<CallLogEntry> {
        val out = ArrayList<CallLogEntry>()
        val uri = CallLog.Calls.CONTENT_URI.buildUpon().appendQueryParameter(CallLog.Calls.LIMIT_PARAM_KEY, fetch.toString()).build()
        try {
            context.contentResolver.query(uri, PROJECTION, selection, args, "${CallLog.Calls.DATE} DESC, ${CallLog.Calls._ID} DESC")?.use { c ->
                while (c.moveToNext() && out.size < fetch) {
                    val number = c.getString(1).orEmpty()
                    val type = CallLogPaging.type(c.getInt(3))
                    val cached = c.getString(2).orEmpty()
                    val name = cached.ifEmpty { lookup.lookup(number, withPhoto = false).name }
                    out += CallLogEntry(
                        id = c.getLong(0).toString(),
                        number = number,
                        name = name,
                        type = type,
                        date_ms = c.getLong(4),
                        duration_s = c.getLong(5).coerceIn(0, Int.MAX_VALUE.toLong()).toInt(),
                        sub_id = subIds.subIdFor(c.getString(6), c.getString(7)),
                        new = type == CallLogType.CALL_LOG_TYPE_MISSED && c.getInt(8) != 0,
                    )
                }
            }
        } catch (e: SecurityException) {
            TLog.w(TAG, "call log query denied: ${e.message}")
        } catch (e: Exception) {
            TLog.w(TAG, "call log query failed", e)
        }
        return out
    }

    private companion object {
        const val TAG = "CallLog"
        val PROJECTION = arrayOf(
            CallLog.Calls._ID,
            CallLog.Calls.NUMBER,
            CallLog.Calls.CACHED_NAME,
            CallLog.Calls.TYPE,
            CallLog.Calls.DATE,
            CallLog.Calls.DURATION,
            CallLog.Calls.PHONE_ACCOUNT_COMPONENT_NAME,
            CallLog.Calls.PHONE_ACCOUNT_ID,
            CallLog.Calls.NEW,
        )
    }
}

/** Query building and paging rules, platform-free for unit tests. */
object CallLogPaging {
    data class Query(val selection: String?, val args: Array<String>?, val limit: Int, val fetch: Int)

    fun clampLimit(requested: Int, max: Int = MAX): Int = if (requested <= 0) max else requested.coerceAtMost(max)

    /** `since_ms` and `before_ms` are both inclusive; 0 = unbounded. One extra row tells `more`. */
    fun query(sinceMs: Long, beforeMs: Long, requestedLimit: Int): Query {
        val limit = clampLimit(requestedLimit)
        val clauses = ArrayList<String>()
        val args = ArrayList<String>()
        if (sinceMs > 0) {
            clauses += "date >= ?"
            args += sinceMs.toString()
        }
        if (beforeMs > 0) {
            clauses += "date <= ?"
            args += beforeMs.toString()
        }
        return Query(
            selection = clauses.takeIf { it.isNotEmpty() }?.joinToString(" AND "),
            args = args.takeIf { it.isNotEmpty() }?.toTypedArray(),
            limit = limit,
            fetch = limit + 1,
        )
    }

    fun page(rows: List<CallLogEntry>, limit: Int): CallLogRepository.Page =
        CallLogRepository.Page(entries = rows.take(limit), more = rows.size > limit)

    /** `CallLog.Calls.*_TYPE` → wire type; vendor-specific types map to UNSPECIFIED. */
    fun type(t: Int): CallLogType = when (t) {
        1 -> CallLogType.CALL_LOG_TYPE_INCOMING
        2 -> CallLogType.CALL_LOG_TYPE_OUTGOING
        3 -> CallLogType.CALL_LOG_TYPE_MISSED
        4 -> CallLogType.CALL_LOG_TYPE_VOICEMAIL
        5 -> CallLogType.CALL_LOG_TYPE_REJECTED
        6 -> CallLogType.CALL_LOG_TYPE_BLOCKED
        7 -> CallLogType.CALL_LOG_TYPE_INCOMING // answered on another device
        else -> CallLogType.CALL_LOG_TYPE_UNSPECIFIED
    }

    const val MAX = 500
}
