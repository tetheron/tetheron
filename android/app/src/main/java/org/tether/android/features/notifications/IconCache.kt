// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.notifications

import android.content.Context
import android.graphics.Bitmap
import androidx.core.graphics.createBitmap
import android.graphics.Canvas
import android.graphics.drawable.Drawable
import android.util.LruCache
import org.tether.android.core.TLog
import org.tether.android.core.isDeviceId
import org.tether.android.core.sha256
import org.tether.android.core.toHex
import java.io.ByteArrayOutputStream
import java.io.File

/**
 * Content-addressed PNG store for notification/app icons. Memory LRU in front of a
 * bounded directory under the app's files dir. Served to the desktop via Blob.
 */
class IconCache(context: Context) {
    private val dir = File(context.filesDir, "icons").apply { mkdirs() }
    private val memory = object : LruCache<String, ByteArray>(2 * 1024 * 1024) {
        override fun sizeOf(key: String, value: ByteArray) = value.size
    }

    /** Hash of the last PNG rendered for a stable icon key (resource/URI icons). */
    private val keyToHash = LruCache<String, String>(512)

    /** Stores [png] and returns its SHA-256 hex. */
    fun put(png: ByteArray): String {
        val hash = sha256(png).toHex()
        if (memory.get(hash) == null) {
            memory.put(hash, png)
            val file = File(dir, "$hash.png")
            if (!file.exists()) {
                try {
                    file.writeBytes(png)
                    trimDisk()
                } catch (e: Exception) {
                    TLog.w(TAG, "icon write failed", e)
                }
            } else {
                file.setLastModified(System.currentTimeMillis())
            }
        }
        return hash
    }

    fun get(hash: String): ByteArray? {
        if (!hash.isDeviceId()) return null // same shape as a sha256 hex; rejects path tricks
        memory.get(hash)?.let { return it }
        val file = File(dir, "$hash.png")
        if (!file.isFile) return null
        return try {
            file.readBytes().also { memory.put(hash, it) }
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
        private const val MAX_FILES = 400
        private const val TAG = "IconCache"
    }
}
