// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.messages

import android.content.ContentResolver
import android.content.ContentUris
import android.content.Context
import android.database.Cursor
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.Telephony
import androidx.core.net.toUri
import org.tether.android.core.TLog
import org.tether.proto.v1.Attachment
import org.tether.proto.v1.Conversation
import org.tether.proto.v1.Message
import org.tether.proto.v1.MessageType
import java.io.InputStream

/**
 * Read-only access to the SMS/MMS providers (ADR-0011: Tether is not the default SMS
 * app, so it never writes). All methods block on provider queries; call on
 * [kotlinx.coroutines.Dispatchers.IO].
 */
class SmsRepository(context: Context) {
    private val cr: ContentResolver = context.contentResolver

    class PartInfo(val id: Long, val mime: String, val size: Long, val name: String)

    // ---- Conversations ---------------------------------------------------------------

    /** Threads whose latest message is newer than [sinceMs] (0 = all), newest first. */
    fun conversations(sinceMs: Long): List<Conversation> {
        val canonical = canonicalAddresses()
        val unreadSms = unreadPerThread(Telephony.Sms.Inbox.CONTENT_URI, Telephony.Sms.THREAD_ID)
        val unreadMms = unreadPerThread(Telephony.Mms.Inbox.CONTENT_URI, Telephony.Mms.THREAD_ID)
        val latest = latestMessagePerThread()
        val out = ArrayList<Conversation>()
        val uri = Telephony.Threads.CONTENT_URI.buildUpon().appendQueryParameter("simple", "true").build()
        // No projection: OEM providers (Samsung) add columns and reject unknown ones; indexes are looked up by name.
        query(uri, null, null, null, "date DESC")?.use { c ->
            val iId = c.getColumnIndex("_id")
            val iDate = c.getColumnIndex("date")
            val iCount = c.getColumnIndex("message_count")
            val iRecipients = c.getColumnIndex("recipient_ids")
            val iSnippet = c.getColumnIndex("snippet")
            val iArchived = c.getColumnIndex("archived")
            while (c.moveToNext()) {
                val id = c.getLong(iId)
                val date = normaliseDate(c.getLongOrZero(iDate))
                if (sinceMs > 0 && date <= sinceMs) continue
                val recipients = c.getStringOrNull(iRecipients).orEmpty().trim().split(' ').mapNotNull { it.toLongOrNull() }
                val addresses = Addresses.distinct(recipients.map { canonical[it] })
                if (addresses.isEmpty() && c.getIntOrZero(iCount) == 0) continue
                out += Conversation(
                    thread_id = id.toString(),
                    addresses = addresses,
                    snippet = c.getStringOrNull(iSnippet).orEmpty(),
                    date_ms = date,
                    unread_count = (unreadSms[id] ?: 0) + (unreadMms[id] ?: 0),
                    message_count = c.getIntOrZero(iCount),
                    archived = iArchived >= 0 && c.getIntOrZero(iArchived) != 0,
                    last_message_id = latest[id].orEmpty(),
                )
            }
        }
        return out
    }

    private fun canonicalAddresses(): Map<Long, String> {
        val map = HashMap<Long, String>()
        query("content://mms-sms/canonical-addresses".toUri(), arrayOf("_id", "address"), null, null, null)?.use { c ->
            while (c.moveToNext()) map[c.getLong(0)] = c.getStringOrNull(1).orEmpty()
        }
        return map
    }

    private fun unreadPerThread(uri: Uri, threadColumn: String): Map<Long, Int> {
        val map = HashMap<Long, Int>()
        query(uri, arrayOf(threadColumn), "read = 0", null, null)?.use { c ->
            while (c.moveToNext()) {
                val t = c.getLong(0)
                map[t] = (map[t] ?: 0) + 1
            }
        }
        return map
    }

    /** Newest message id per thread across both tables (single scan of three small columns each). */
    private fun latestMessagePerThread(): Map<Long, String> {
        class Best(var id: String, var date: Long)
        val best = HashMap<Long, Best>()
        query(Telephony.Sms.CONTENT_URI, arrayOf("_id", "thread_id", "date"), null, null, "date DESC")?.use { c ->
            while (c.moveToNext()) {
                val t = c.getLong(1)
                if (t !in best) best[t] = Best(MessageDiff.smsId(c.getLong(0)), c.getLong(2))
            }
        }
        query(Telephony.Mms.CONTENT_URI, arrayOf("_id", "thread_id", "date"), null, null, "date DESC")?.use { c ->
            while (c.moveToNext()) {
                val t = c.getLong(1)
                val date = normaliseDate(c.getLong(2))
                val cur = best[t]
                if (cur == null || date > cur.date) best[t] = Best(MessageDiff.mmsId(c.getLong(0)), date)
            }
        }
        return best.mapValues { it.value.id }
    }

    // ---- Messages --------------------------------------------------------------------

    /**
     * One page of a thread, newest first. [beforeMs] is exclusive (0 = now); returns the
     * messages and whether older ones exist.
     */
    fun thread(threadId: Long, beforeMs: Long, limit: Int): Pair<List<Message>, Boolean> {
        val n = limit.coerceIn(1, MAX_PAGE)
        val before = if (beforeMs > 0) beforeMs else Long.MAX_VALUE
        val sms = querySms("thread_id = ? AND date < ?", arrayOf(threadId.toString(), before.toString()), n + 1)
        // MMS dates are whole seconds: round the bound up so a same-second MMS is not lost between pages.
        val mms = queryMms("thread_id = ? AND date < ?", arrayOf(threadId.toString(), ((before + 999) / 1000).toString()), n + 1)
        return merge(sms, mms, n)
    }

    /** Cross-thread catch-up: every message with `date_ms >= sinceMs`, newest first. */
    fun since(sinceMs: Long, limit: Int): Pair<List<Message>, Boolean> {
        val n = limit.coerceIn(1, MAX_PAGE)
        val sms = querySms("date >= ?", arrayOf(sinceMs.toString()), n + 1)
        val mms = queryMms("date >= ?", arrayOf((sinceMs / 1000).toString()), n + 1)
        return merge(sms, mms, n)
    }

    fun sms(id: Long): Message? = querySms("_id = ?", arrayOf(id.toString()), 1).firstOrNull()
    fun mms(id: Long): Message? = queryMms("_id = ?", arrayOf(id.toString()), 1).firstOrNull()

    /** Looks for the provider row the platform stored for an SMS we just sent. */
    fun findSentSms(address: String, body: String, notBeforeMs: Long): Long? {
        query(
            Telephony.Sms.Sent.CONTENT_URI, arrayOf("_id", "address", "body", "date"),
            "date >= ?", arrayOf((notBeforeMs - 60_000).toString()), "date DESC LIMIT 20",
        )?.use { c ->
            while (c.moveToNext()) {
                if (Addresses.same(c.getStringOrNull(1), address) && c.getStringOrNull(2) == body) return c.getLong(0)
            }
        }
        return null
    }

    private fun merge(sms: List<Message>, mms: List<Message>, limit: Int): Pair<List<Message>, Boolean> {
        val all = (sms + mms).sortedByDescending { it.date_ms }
        return all.take(limit) to (all.size > limit)
    }

    private fun querySms(selection: String, args: Array<String>, limit: Int): List<Message> {
        val out = ArrayList<Message>()
        val projection = arrayOf("_id", "thread_id", "address", "body", "date", "type", "read", "sub_id")
        query(Telephony.Sms.CONTENT_URI, projection, selection, args, "date DESC LIMIT $limit")?.use { c ->
            while (c.moveToNext() && out.size < limit) {
                out += Message(
                    id = MessageDiff.smsId(c.getLong(0)),
                    thread_id = c.getLong(1).toString(),
                    addresses = Addresses.distinct(listOf(c.getStringOrNull(2))),
                    body = c.getStringOrNull(3).orEmpty(),
                    date_ms = c.getLong(4),
                    type = smsType(c.getInt(5)),
                    read = c.getIntOrZero(6) != 0,
                    sub_id = c.getIntOr(7, -1),
                )
            }
        }
        return out
    }

    private fun queryMms(selection: String, args: Array<String>, limit: Int): List<Message> {
        val out = ArrayList<Message>()
        val projection = arrayOf("_id", "thread_id", "date", "msg_box", "read", "sub", "sub_id", "m_type")
        val sel = "($selection) AND m_type IN ($M_TYPE_SEND_REQ, $M_TYPE_RETRIEVE_CONF)"
        query(Telephony.Mms.CONTENT_URI, projection, sel, args, "date DESC LIMIT $limit")?.use { c ->
            while (c.moveToNext() && out.size < limit) {
                val id = c.getLong(0)
                val box = c.getInt(3)
                val parts = parts(id)
                val addrs = addresses(id, inbox = box == Telephony.Mms.MESSAGE_BOX_INBOX)
                out += Message(
                    id = MessageDiff.mmsId(id),
                    thread_id = c.getLong(1).toString(),
                    addresses = addrs,
                    body = parts.text,
                    date_ms = normaliseDate(c.getLong(2)),
                    type = mmsBox(box),
                    read = c.getIntOrZero(4) != 0,
                    sub_id = c.getIntOr(6, -1),
                    attachments = parts.attachments,
                    mms = true,
                    subject = c.getStringOrNull(5).orEmpty(),
                )
            }
        }
        return out
    }

    private class Parts(val text: String, val attachments: List<Attachment>)

    private fun parts(mmsId: Long): Parts {
        val text = StringBuilder()
        val attachments = ArrayList<Attachment>()
        val projection = arrayOf("_id", "ct", "name", "fn", "cl", "text", "_data")
        query(Telephony.Mms.Part.CONTENT_URI, projection, "mid = ?", arrayOf(mmsId.toString()), "seq ASC, _id ASC")?.use { c ->
            while (c.moveToNext()) {
                val partId = c.getLong(0)
                val ct = c.getStringOrNull(1)?.lowercase().orEmpty()
                when {
                    ct == "application/smil" -> Unit
                    ct == "text/plain" -> {
                        val t = c.getStringOrNull(5) ?: readPartText(partId)
                        if (!t.isNullOrEmpty()) {
                            if (text.isNotEmpty()) text.append('\n')
                            text.append(t)
                        }
                    }
                    ct.isEmpty() -> Unit
                    else -> {
                        val name = c.getStringOrNull(2) ?: c.getStringOrNull(3) ?: c.getStringOrNull(4) ?: "part-$partId"
                        var width = 0
                        var height = 0
                        if (ct.startsWith("image/")) {
                            imageBounds(partId)?.let { (w, h) -> width = w; height = h }
                        }
                        attachments += Attachment(
                            part_id = partId.toString(), mime = ct, size = partSize(partId), name = name, width = width, height = height,
                        )
                    }
                }
            }
        }
        return Parts(text.toString(), attachments)
    }

    private fun addresses(mmsId: Long, inbox: Boolean): List<String> {
        val uri = Telephony.Mms.CONTENT_URI.buildUpon().appendPath(mmsId.toString()).appendPath("addr").build()
        val from = ArrayList<String?>()
        val others = ArrayList<String?>()
        query(uri, arrayOf("address", "type"), null, null, null)?.use { c ->
            while (c.moveToNext()) {
                val a = c.getStringOrNull(0)
                when (c.getIntOrZero(1)) {
                    ADDR_FROM -> from += a
                    else -> others += a
                }
            }
        }
        // INBOX: the sender first, then the other parties (group MMS). Sent: the recipients.
        return Addresses.distinct(if (inbox) from + others else others + from)
    }

    private fun readPartText(partId: Long): String? = try {
        openPart(partId)?.use { it.readBytes().toString(Charsets.UTF_8) }
    } catch (e: Exception) {
        null
    }

    private fun imageBounds(partId: Long): Pair<Int, Int>? = try {
        openPart(partId)?.use { input ->
            val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeStream(input, null, opts)
            if (opts.outWidth > 0 && opts.outHeight > 0) opts.outWidth to opts.outHeight else null
        }
    } catch (e: Exception) {
        null
    }

    // ---- Attachments -----------------------------------------------------------------

    fun partUri(partId: Long): Uri = ContentUris.withAppendedId(Telephony.Mms.Part.CONTENT_URI, partId)

    fun openPart(partId: Long): InputStream? = try {
        cr.openInputStream(partUri(partId))
    } catch (e: Exception) {
        TLog.d(TAG, "cannot open part $partId: ${e.message}")
        null
    }

    fun partSize(partId: Long): Long = try {
        cr.openAssetFileDescriptor(partUri(partId), "r")?.use { afd ->
            val l = afd.length
            if (l >= 0) l else afd.parcelFileDescriptor.statSize.coerceAtLeast(0)
        } ?: 0L
    } catch (e: Exception) {
        0L
    }

    fun partInfo(partId: Long): PartInfo? {
        query(Telephony.Mms.Part.CONTENT_URI, arrayOf("_id", "ct", "name", "fn", "cl"), "_id = ?", arrayOf(partId.toString()), null)?.use { c ->
            if (!c.moveToFirst()) return null
            val ct = c.getStringOrNull(1) ?: "application/octet-stream"
            val name = c.getStringOrNull(2) ?: c.getStringOrNull(3) ?: c.getStringOrNull(4) ?: "part-$partId"
            return PartInfo(partId, ct, partSize(partId), name)
        }
        return null
    }

    // ---- Change tracking -------------------------------------------------------------

    /**
     * Cheap id/box/read window of both tables for [MessageDiff]: the newest [window] rows by
     * `_id` (so new messages are always inside it, however large the table), plus whether the
     * window is full (deletions below a full window are not observable and not reported).
     */
    fun snapshot(window: Int = TRACK_WINDOW): MessageDiff.Snapshot {
        val sms = HashMap<Long, MessageDiff.Row>()
        val mms = HashMap<Long, MessageDiff.Row>()
        query(Telephony.Sms.CONTENT_URI, arrayOf("_id", "type", "read", "date"), null, null, "_id DESC LIMIT $window")?.use { c ->
            while (c.moveToNext() && sms.size < window) sms[c.getLong(0)] = MessageDiff.Row(c.getInt(1), c.getIntOrZero(2) != 0, c.getLong(3))
        }
        query(Telephony.Mms.CONTENT_URI, arrayOf("_id", "msg_box", "read", "date"), "m_type IN ($M_TYPE_SEND_REQ, $M_TYPE_RETRIEVE_CONF)", null, "_id DESC LIMIT $window")?.use { c ->
            while (c.moveToNext() && mms.size < window) mms[c.getLong(0)] = MessageDiff.Row(c.getInt(1), c.getIntOrZero(2) != 0, normaliseDate(c.getLong(3)))
        }
        return MessageDiff.Snapshot(sms, mms, smsWindowFull = sms.size >= window, mmsWindowFull = mms.size >= window)
    }

    // ---- Helpers ---------------------------------------------------------------------

    private fun query(uri: Uri, projection: Array<String>?, selection: String?, args: Array<String>?, sort: String?): Cursor? = try {
        cr.query(uri, projection, selection, args, sort)
    } catch (e: SecurityException) {
        TLog.w(TAG, "query denied for $uri: ${e.message}")
        null
    } catch (e: Exception) {
        TLog.w(TAG, "query failed for $uri: ${e.message}")
        null
    }

    private fun Cursor.getStringOrNull(i: Int): String? = if (i < 0 || isNull(i)) null else getString(i)
    private fun Cursor.getLongOrZero(i: Int): Long = if (i < 0 || isNull(i)) 0L else getLong(i)
    private fun Cursor.getIntOrZero(i: Int): Int = if (i < 0 || isNull(i)) 0 else getInt(i)
    private fun Cursor.getIntOr(i: Int, default: Int): Int = if (i < 0 || isNull(i)) default else getInt(i)

    companion object {
        private const val TAG = "SmsRepo"
        const val MAX_PAGE = 200
        const val TRACK_WINDOW = 5_000
        private const val ADDR_FROM = 137
        private const val M_TYPE_SEND_REQ = 128
        private const val M_TYPE_RETRIEVE_CONF = 132

        /** MMS stores seconds, SMS milliseconds; anything below 10^11 is seconds. */
        fun normaliseDate(d: Long): Long = if (d in 1 until 100_000_000_000L) d * 1000 else d

        fun smsType(type: Int): MessageType = when (type) {
            Telephony.Sms.MESSAGE_TYPE_INBOX -> MessageType.MESSAGE_TYPE_INBOX
            Telephony.Sms.MESSAGE_TYPE_SENT -> MessageType.MESSAGE_TYPE_SENT
            Telephony.Sms.MESSAGE_TYPE_DRAFT -> MessageType.MESSAGE_TYPE_DRAFT
            Telephony.Sms.MESSAGE_TYPE_OUTBOX -> MessageType.MESSAGE_TYPE_OUTBOX
            Telephony.Sms.MESSAGE_TYPE_FAILED -> MessageType.MESSAGE_TYPE_FAILED
            Telephony.Sms.MESSAGE_TYPE_QUEUED -> MessageType.MESSAGE_TYPE_QUEUED
            else -> MessageType.MESSAGE_TYPE_UNSPECIFIED
        }

        fun mmsBox(box: Int): MessageType = when (box) {
            Telephony.Mms.MESSAGE_BOX_INBOX -> MessageType.MESSAGE_TYPE_INBOX
            Telephony.Mms.MESSAGE_BOX_SENT -> MessageType.MESSAGE_TYPE_SENT
            Telephony.Mms.MESSAGE_BOX_DRAFTS -> MessageType.MESSAGE_TYPE_DRAFT
            Telephony.Mms.MESSAGE_BOX_OUTBOX -> MessageType.MESSAGE_TYPE_OUTBOX
            Telephony.Mms.MESSAGE_BOX_FAILED -> MessageType.MESSAGE_TYPE_FAILED
            else -> MessageType.MESSAGE_TYPE_UNSPECIFIED
        }
    }
}
