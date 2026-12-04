// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.files

import android.content.ContentResolver
import android.content.ContentValues
import android.net.Uri
import android.os.Environment
import android.provider.MediaStore
import org.tether.android.transport.StreamSink
import org.tether.proto.v1.StreamOpen
import java.io.IOException
import java.io.OutputStream

/**
 * [StreamSink] that writes into MediaStore Downloads under `Downloads/Tether/` with
 * `IS_PENDING = 1` while receiving (the MediaStore analogue of a temporary name) and
 * clears the flag on completion; the row is deleted on failure.
 */
class DownloadSink(
    private val cr: ContentResolver,
    private val name: String,
    private val mime: String,
    private val onProgress: (Long, Long) -> Unit,
    private val onDone: (Uri?, String?) -> Unit,
) : StreamSink {
    @Volatile var uri: Uri? = null
        private set

    override fun open(open: StreamOpen): OutputStream {
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, sanitise(name.ifBlank { open.name }))
            put(MediaStore.Downloads.MIME_TYPE, mime.ifBlank { open.mime }.ifBlank { "application/octet-stream" })
            put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/Tether")
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
        val u = cr.insert(collection, values) ?: throw IOException("MediaStore refused the download row")
        uri = u
        return cr.openOutputStream(u, "w") ?: throw IOException("cannot open $u for writing")
    }

    override fun progress(bytes: Long, total: Long) = onProgress(bytes, total)

    override fun complete() {
        val u = uri
        if (u != null) {
            cr.update(u, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
        }
        onDone(u, null)
    }

    override fun fail(reason: String) {
        uri?.let { runCatching { cr.delete(it, null, null) } }
        uri = null
        onDone(null, reason)
    }

    companion object {
        /** Base name only: no separators, no leading dot, no control characters (docs/reference/protocol.md). */
        fun sanitise(raw: String): String {
            var n = raw.substringAfterLast('/').substringAfterLast('\\')
            n = n.filter { it.code >= 0x20 && it != '\u007f' }.trim()
            n = n.trimStart('.')
            if (n.isEmpty()) n = "file"
            return n.take(200)
        }
    }
}
