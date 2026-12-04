// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.photos

import android.content.ContentResolver
import android.content.ContentUris
import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.os.Bundle
import android.provider.MediaStore
import android.util.Size
import org.tether.android.core.TLog
import org.tether.proto.v1.MediaItem
import org.tether.proto.v1.MediaKind
import java.io.ByteArrayOutputStream
import java.io.InputStream

/**
 * Gallery access over `MediaStore.Files` filtered to images and videos
 * (docs/reference/protocol.md "Photos"). Blocking; call on Dispatchers.IO.
 */
class PhotosRepository(private val context: Context) {
    private val cr: ContentResolver = context.contentResolver
    private val collection: Uri = MediaStore.Files.getContentUri(MediaStore.VOLUME_EXTERNAL)

    class ItemInfo(val uri: Uri, val name: String, val mime: String, val size: Long)

    /**
     * Newest first by `COALESCE(NULLIF(datetaken,0), date_added*1000)`; [beforeMs] is
     * *inclusive* (`<=`) so items that share the boundary timestamp are not skipped between
     * pages — the desktop de-duplicates by id (docs/reference/protocol.md "Photos"). Falls back to
     * `date_added` ordering if the provider rejects the expression.
     */
    fun query(kind: MediaKind, limit: Int, beforeMs: Long, album: String): Pair<List<MediaItem>, Boolean> {
        val n = limit.coerceIn(1, MAX_LIMIT)
        return try {
            run(kind, n, beforeMs, album, DATE_EXPR)
        } catch (e: IllegalArgumentException) {
            TLog.w(TAG, "provider rejected the date expression; falling back to date_added")
            run(kind, n, beforeMs, album, "date_added*1000")
        } catch (e: SecurityException) {
            TLog.w(TAG, "media query denied: ${e.message}")
            emptyList<MediaItem>() to false
        }
    }

    private fun run(kind: MediaKind, limit: Int, beforeMs: Long, album: String, dateExpr: String): Pair<List<MediaItem>, Boolean> {
        val sel = StringBuilder()
        val args = ArrayList<String>()
        when (kind) {
            MediaKind.MEDIA_KIND_IMAGE, MediaKind.MEDIA_KIND_SCREENSHOT -> sel.append("media_type = ${MediaStore.Files.FileColumns.MEDIA_TYPE_IMAGE}")
            MediaKind.MEDIA_KIND_VIDEO -> sel.append("media_type = ${MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO}")
            else -> sel.append("media_type IN (${MediaStore.Files.FileColumns.MEDIA_TYPE_IMAGE}, ${MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO})")
        }
        if (kind == MediaKind.MEDIA_KIND_SCREENSHOT) {
            sel.append(" AND (bucket_display_name LIKE ? OR relative_path LIKE ?)")
            args += "%Screenshots%"; args += "%Screenshots%"
        }
        if (album.isNotEmpty()) {
            sel.append(" AND bucket_display_name = ?")
            args += album
        }
        if (beforeMs > 0) {
            sel.append(" AND ($dateExpr) <= ?")
            args += beforeMs.toString()
        }
        val queryArgs = Bundle().apply {
            putString(ContentResolver.QUERY_ARG_SQL_SELECTION, sel.toString())
            putStringArray(ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, args.toTypedArray())
            putString(ContentResolver.QUERY_ARG_SQL_SORT_ORDER, "$dateExpr DESC, _id DESC")
            putInt(ContentResolver.QUERY_ARG_LIMIT, limit + 1)
        }
        val out = ArrayList<MediaItem>()
        cr.query(collection, PROJECTION, queryArgs, null)?.use { c ->
            val iId = c.getColumnIndexOrThrow("_id")
            val iName = c.getColumnIndex("_display_name")
            val iMime = c.getColumnIndex("mime_type")
            val iTaken = c.getColumnIndex("datetaken")
            val iAdded = c.getColumnIndex("date_added")
            val iSize = c.getColumnIndex("_size")
            val iW = c.getColumnIndex("width")
            val iH = c.getColumnIndex("height")
            val iDur = c.getColumnIndex("duration")
            val iBucket = c.getColumnIndex("bucket_display_name")
            val iPath = c.getColumnIndex("relative_path")
            val iType = c.getColumnIndex("media_type")
            val iOrient = c.getColumnIndex("orientation")
            while (c.moveToNext() && out.size <= limit) {
                val taken = c.longOr(iTaken, 0)
                val added = c.longOr(iAdded, 0)
                val isVideo = c.intOr(iType, 0) == MediaStore.Files.FileColumns.MEDIA_TYPE_VIDEO
                val bucket = c.stringOr(iBucket)
                val path = c.stringOr(iPath)
                out += MediaItem(
                    id = c.getLong(iId).toString(),
                    name = c.stringOr(iName),
                    mime = c.stringOr(iMime),
                    date_ms = if (taken > 0) taken else added * 1000,
                    size = c.longOr(iSize, 0),
                    width = c.intOr(iW, 0),
                    height = c.intOr(iH, 0),
                    duration_ms = if (isVideo) c.longOr(iDur, 0) else 0,
                    album = bucket,
                    kind = when {
                        isVideo -> MediaKind.MEDIA_KIND_VIDEO
                        bucket.contains("Screenshots", true) || path.contains("Screenshots", true) -> MediaKind.MEDIA_KIND_SCREENSHOT
                        else -> MediaKind.MEDIA_KIND_IMAGE
                    },
                    orientation = c.intOr(iOrient, 0),
                )
            }
        }
        val more = out.size > limit
        return out.take(limit) to more
    }

    fun uriFor(id: Long): Uri = ContentUris.withAppendedId(collection, id)

    fun info(id: Long): ItemInfo? = try {
        cr.query(uriFor(id), arrayOf("_display_name", "mime_type", "_size"), null, null, null)?.use { c ->
            if (!c.moveToFirst()) return null
            var size = c.longOr(2, -1)
            if (size <= 0) size = cr.openAssetFileDescriptor(uriFor(id), "r")?.use { it.length.takeIf { l -> l >= 0 } ?: it.parcelFileDescriptor.statSize } ?: -1
            if (size <= 0) null else ItemInfo(uriFor(id), c.stringOr(0).ifEmpty { "media-$id" }, c.stringOr(1).ifEmpty { "application/octet-stream" }, size)
        }
    } catch (e: Exception) {
        TLog.d(TAG, "info($id) failed: ${e.message}")
        null
    }

    fun open(id: Long): InputStream? = try {
        cr.openInputStream(uriFor(id))
    } catch (e: Exception) {
        null
    }

    /** JPEG thumbnail with longest edge ≤ [maxPx], shrunk in quality until ≤ 256 KiB. */
    fun thumbnail(id: Long, maxPx: Int): ByteArray? {
        val px = maxPx.coerceIn(64, 1024)
        val bitmap: Bitmap = try {
            cr.loadThumbnail(uriFor(id), Size(px, px), null)
        } catch (e: Exception) {
            TLog.d(TAG, "thumbnail($id) failed: ${e.message}")
            return null
        }
        try {
            var quality = 85
            while (true) {
                val out = ByteArrayOutputStream(64 * 1024)
                bitmap.compress(Bitmap.CompressFormat.JPEG, quality, out)
                if (out.size() <= MAX_THUMB_BYTES || quality <= 30) return out.toByteArray()
                quality -= 15
            }
        } finally {
            bitmap.recycle()
        }
    }

    /** Direct delete (needs MANAGE_EXTERNAL_STORAGE or ownership); returns the ids actually removed. */
    fun deleteDirect(ids: List<Long>): List<Long> = ids.filter { id ->
        val viaProvider = try {
            cr.delete(uriFor(id), null, null) > 0
        } catch (e: Exception) {
            TLog.d(TAG, "provider delete of $id failed: ${e.message}")
            false
        }
        viaProvider || deleteFile(id)
    }

    /**
     * Fallback for all-files access: some OEM providers refuse cross-app deletes even with
     * MANAGE_EXTERNAL_STORAGE, but the file itself can be removed; the row is then dropped.
     */
    @Suppress("DEPRECATION")
    private fun deleteFile(id: Long): Boolean = try {
        val path = cr.query(uriFor(id), arrayOf(android.provider.MediaStore.MediaColumns.DATA), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
        val file = path?.let { java.io.File(it) }
        if (file != null && file.exists() && file.delete()) {
            runCatching { cr.delete(uriFor(id), null, null) }
            android.media.MediaScannerConnection.scanFile(context, arrayOf(file.absolutePath), null, null)
            true
        } else {
            false
        }
    } catch (e: Exception) {
        TLog.d(TAG, "file delete of $id failed: ${e.message}")
        false
    }

    private fun android.database.Cursor.stringOr(i: Int): String = if (i < 0 || isNull(i)) "" else getString(i) ?: ""
    private fun android.database.Cursor.longOr(i: Int, d: Long): Long = if (i < 0 || isNull(i)) d else getLong(i)
    private fun android.database.Cursor.intOr(i: Int, d: Int): Int = if (i < 0 || isNull(i)) d else getInt(i)

    companion object {
        private const val TAG = "PhotosRepo"
        const val MAX_LIMIT = 500
        const val MAX_THUMB_BYTES = 256 * 1024
        private const val DATE_EXPR = "COALESCE(NULLIF(datetaken, 0), date_added*1000)"
        private val PROJECTION = arrayOf(
            "_id", "_display_name", "mime_type", "datetaken", "date_added", "_size", "width", "height",
            "duration", "bucket_display_name", "relative_path", "media_type", "orientation",
        )
    }
}
