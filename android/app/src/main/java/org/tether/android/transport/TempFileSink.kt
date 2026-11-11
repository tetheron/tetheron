// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport

import kotlinx.coroutines.CompletableDeferred
import org.tether.proto.v1.StreamOpen
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.OutputStream

/**
 * [StreamSink] that writes into `<dir>/<name>.part` and renames to `<dir>/<name>` on
 * completion; the partial file is deleted on failure. [result] completes with the final
 * file or fails with the reason.
 */
class TempFileSink(dir: File, name: String) : StreamSink {
    init {
        require(isSafeName(name)) { "unsafe temp file name" }
    }

    private val partial = File(dir, "$name.part")
    private val target = File(dir, name)
    val result = CompletableDeferred<File>()
    @Volatile var open: StreamOpen? = null
        private set

    override fun open(open: StreamOpen): OutputStream {
        this.open = open
        partial.parentFile?.mkdirs()
        return FileOutputStream(partial)
    }

    override fun complete() {
        var placed = false
        try {
            if (partial.renameTo(target)) {
                placed = true
            } else {
                // Cross-filesystem fallback: stage a copy next to the target, then rename atomically.
                val staging = File(target.path + ".copy")
                partial.copyTo(staging, overwrite = true)
                if (!staging.renameTo(target)) {
                    staging.delete()
                    throw IOException("cannot place ${target.name}")
                }
                placed = true
            }
        } catch (e: Exception) {
            target.delete()
            result.completeExceptionally(IOException("finishing ${target.name} failed: ${e.message}", e))
        } finally {
            partial.delete()
            if (placed) result.complete(target)
        }
    }

    override fun fail(reason: String) {
        partial.delete()
        target.delete()
        result.completeExceptionally(IOException(reason))
    }

    companion object {
        private val SAFE_NAME = Regex("[A-Za-z0-9._-]{1,80}")

        /** Names come from peer ids; refuse anything that is not a plain token. */
        fun isSafeName(name: String): Boolean = SAFE_NAME.matches(name) && !name.startsWith(".")
    }
}
