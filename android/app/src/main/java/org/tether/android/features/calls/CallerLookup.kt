// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

import android.content.Context
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.core.net.toUri
import android.provider.ContactsContract
import android.util.LruCache
import org.tether.android.core.Permissions
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.features.blobs.BlobStore

/**
 * Number → contact display name and photo blob (served by `BlobRequest`). Uses
 * `PhoneLookup`, which does the platform's number matching. Respects the Contacts switch
 * ("Names and photos for callers and messages"). Blocking; call on Dispatchers.IO.
 */
class CallerLookup(
    private val context: Context,
    private val blobs: BlobStore,
    private val settings: SettingsRepository,
) {
    data class Caller(val name: String, val photoHash: String) {
        companion object {
            val NONE = Caller("", "")
        }
    }

    private class Cached(val caller: Caller, val at: Long)

    private val cache = LruCache<String, Cached>(128)

    fun allowed(): Boolean = settings.state.value?.syncContacts != false && Permissions.contacts(context)

    fun lookup(number: String, withPhoto: Boolean = true): Caller {
        if (number.isBlank() || !allowed()) return Caller.NONE
        val now = System.currentTimeMillis()
        val key = if (withPhoto) "p:$number" else "n:$number"
        cache.get(key)?.let { if (now - it.at < TTL_MS) return it.caller }
        val caller = query(number, withPhoto)
        cache.put(key, Cached(caller, now))
        return caller
    }

    fun clear() = cache.evictAll()

    private fun query(number: String, withPhoto: Boolean): Caller {
        val uri = Uri.withAppendedPath(ContactsContract.PhoneLookup.CONTENT_FILTER_URI, Uri.encode(number))
        val projection = arrayOf(ContactsContract.PhoneLookup.DISPLAY_NAME, ContactsContract.PhoneLookup.PHOTO_THUMBNAIL_URI)
        return try {
            context.contentResolver.query(uri, projection, null, null, null)?.use { c ->
                if (!c.moveToFirst()) return Caller.NONE
                val name = c.getString(0).orEmpty()
                val photo = if (withPhoto) c.getString(1)?.let { photoHash(it.toUri()) }.orEmpty() else ""
                Caller(name, photo)
            } ?: Caller.NONE
        } catch (e: SecurityException) {
            TLog.w(TAG, "contact lookup denied: ${e.message}")
            Caller.NONE
        } catch (e: Exception) {
            TLog.w(TAG, "contact lookup failed: ${e.message}")
            Caller.NONE
        }
    }

    private fun photoHash(uri: Uri): String = try {
        context.contentResolver.openInputStream(uri)?.use { input ->
            val bmp = BitmapFactory.decodeStream(input) ?: return ""
            val (bytes, mime) = BlobStore.encodeArt(bmp, maxPx = PHOTO_PX)
            bmp.recycle()
            blobs.put(bytes, mime)
        }.orEmpty()
    } catch (e: Exception) {
        ""
    }

    private companion object {
        const val TAG = "Calls"
        const val TTL_MS = 10 * 60_000L
        const val PHOTO_PX = 256
    }
}
