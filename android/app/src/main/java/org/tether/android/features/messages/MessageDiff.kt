// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.messages

/**
 * Diff between two snapshots of the `sms` and `mms` tables (id → box/read/date). Drives
 * `MessageEvent` pushes from the provider ContentObserver. Pure Kotlin.
 */
object MessageDiff {
    data class Row(val box: Int, val read: Boolean, val dateMs: Long)

    /**
     * The newest rows of each table by `_id`. When a window is *full* (the table has more rows
     * than the window) only ids at or above the window's lowest id are observable; an old row
     * missing from a full window merely fell out of it and is not a deletion.
     */
    data class Snapshot(
        val sms: Map<Long, Row>,
        val mms: Map<Long, Row>,
        val smsWindowFull: Boolean = false,
        val mmsWindowFull: Boolean = false,
    ) {
        val maxSmsId: Long get() = sms.keys.maxOrNull() ?: 0L
        val maxMmsId: Long get() = mms.keys.maxOrNull() ?: 0L
        val minSmsId: Long get() = sms.keys.minOrNull() ?: 0L
        val minMmsId: Long get() = mms.keys.minOrNull() ?: 0L

        companion object {
            val EMPTY = Snapshot(emptyMap(), emptyMap())
        }
    }

    sealed interface Change {
        val id: String

        /** New row or changed box/read flag; the caller re-reads the message. */
        data class Upsert(override val id: String, val rawId: Long, val mms: Boolean) : Change

        data class Deleted(override val id: String) : Change
    }

    fun diff(old: Snapshot, new: Snapshot): List<Change> {
        val out = ArrayList<Change>()
        fun table(o: Map<Long, Row>, n: Map<Long, Row>, newFull: Boolean, newMin: Long, prefix: String, mms: Boolean) {
            for ((id, row) in n) {
                val prev = o[id]
                if (prev == null || prev.box != row.box || prev.read != row.read) out += Change.Upsert("$prefix:$id", id, mms)
            }
            for (id in o.keys) {
                if (id in n) continue
                // Below a full window the row is simply out of view; at or above it, it is gone.
                if (newFull && id < newMin) continue
                out += Change.Deleted("$prefix:$id")
            }
        }
        table(old.sms, new.sms, new.smsWindowFull, new.minSmsId, "sms", mms = false)
        table(old.mms, new.mms, new.mmsWindowFull, new.minMmsId, "mms", mms = true)
        return out
    }

    fun smsId(raw: Long) = "sms:$raw"
    fun mmsId(raw: Long) = "mms:$raw"

    /** Parses "sms:<id>" / "mms:<id>"; null for anything else. */
    fun parseId(id: String): Pair<Boolean, Long>? {
        val mms = when {
            id.startsWith("sms:") -> false
            id.startsWith("mms:") -> true
            else -> return null
        }
        val raw = id.substring(4).toLongOrNull() ?: return null
        return mms to raw
    }
}
