// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.blobs

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.drawable.Drawable
import android.util.LruCache
import androidx.core.graphics.createBitmap
import org.tether.android.core.TLog
import org.tether.android.core.isDeviceId
import org.tether.android.core.sha256
import org.tether.android.core.toHex
import java.io.ByteArrayOutputStream
import java.io.File

/**
 * Content-addressed store for small images served to the desktop via `Blob`
 * (notification icons as PNG, album art as JPEG or PNG). Memory LRU in front of a
 * bounded directory under the app's files dir. The mime type is kept with each entry
 * (encoded in the file extension) so `Blob.mime` is always right.
 */
class BlobStore(context: Context) {
    class Entry(val bytes: ByteArray, val mime: String)

    private val dir = File(context.filesDir, "icons").apply { mkdirs() }
    private val memory = object : LruCache<String, Entry>(4 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Entry) = value.bytes.size
    }

    /** Hash of the last image rendered for a stable key (resource/URI icons, media tokens). */
    private val keyToHash = LruCache<String, String>(512)

    /** Stores [bytes] with [mime] and returns the SHA-256 hex. */
    fun put(bytes: ByteArray, mime: String = MIME_PNG): String {
        val hash = sha256(bytes).toHex()
        if (memory.get(hash) == null) {
            memory.put(hash, Entry(bytes, mime))
            val file = File(dir, "$hash.${extensionFor(mime)}")
            if (!file.exists()) {
                try {
                    file.writeBytes(bytes)
                    trimDisk()
                } catch (e: Exception) {
                    TLog.w(TAG, "blob write failed", e)
                }
            } else {
                file.setLastModified(System.currentTimeMillis())
            }
        }
        return hash
    }

    fun get(hash: String): Entry? {
        if (!hash.isDeviceId()) return null // same shape as a sha256 hex; rejects path tricks
        memory.get(hash)?.let { return it }
        val file = EXTENSIONS.values.asSequence().map { File(dir, "$hash.$it") }.firstOrNull { it.isFile } ?: return null
        return try {
            Entry(file.readBytes(), mimeFor(file.extension)).also { memory.put(hash, it) }
        } catch (e: Exception) {
            null
        }
    }

    fun rememberKey(key: String, hash: String) = keyToHash.put(key, hash)
    fun hashForKey(key: String): String? = keyToHash.get(key)?.takeIf { get(it) != null }

    /** Renders any drawable to a [size]×[size] ARGB PNG. */
    fun render(drawable: Drawable, size: Int = ICON_SIZE): ByteArray {
        val bitmap = createBitmap(size, size)
        val canvas = Canvas(bitmap)
        drawable.setBounds(0, 0, size, size)
        drawable.draw(canvas)
        val out = ByteArrayOutputStream(8 * 1024)
        bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        bitmap.recycle()
        return out.toByteArray()
    }

    private fun trimDisk() {
        val files = dir.listFiles() ?: return
        if (files.size <= MAX_FILES) return
        files.sortedBy { it.lastModified() }.take(files.size - MAX_FILES).forEach { it.delete() }
    }

    companion object {
        const val ICON_SIZE = 96
        const val MIME_PNG = "image/png"
        const val MIME_JPEG = "image/jpeg"
        private const val MAX_FILES = 600
        private const val TAG = "Blobs"
        private val EXTENSIONS = mapOf(MIME_PNG to "png", MIME_JPEG to "jpg")

        fun extensionFor(mime: String): String = EXTENSIONS[mime] ?: "bin"
        fun mimeFor(extension: String): String = EXTENSIONS.entries.firstOrNull { it.value == extension }?.key ?: "application/octet-stream"

        /** Encodes a bitmap as JPEG, or PNG when it has transparency, scaled so its longest edge is ≤ [maxPx]. */
        fun encodeArt(bitmap: Bitmap, maxPx: Int = ART_SIZE, jpegQuality: Int = 85): Pair<ByteArray, String> {
            val scale = maxPx.toFloat() / maxOf(bitmap.width, bitmap.height).coerceAtLeast(1)
            val scaled = if (scale < 1f) {
                Bitmap.createScaledBitmap(bitmap, (bitmap.width * scale).toInt().coerceAtLeast(1), (bitmap.height * scale).toInt().coerceAtLeast(1), true)
            } else bitmap
            val alpha = scaled.hasAlpha() && scaled.config == Bitmap.Config.ARGB_8888
            val out = ByteArrayOutputStream(32 * 1024)
            val mime = if (alpha) {
                scaled.compress(Bitmap.CompressFormat.PNG, 100, out)
                MIME_PNG
            } else {
                scaled.compress(Bitmap.CompressFormat.JPEG, jpegQuality, out)
                MIME_JPEG
            }
            if (scaled !== bitmap) scaled.recycle()
            return out.toByteArray() to mime
        }

        const val ART_SIZE = 512
    }
}
