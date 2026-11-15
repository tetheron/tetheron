// SPDX-License-Identifier: GPL-3.0-or-later
// Technique after scrcpy's CleanUp.java (Apache-2.0); own implementation.
package org.tether.shell

import android.system.Os
import java.io.File
import java.io.OutputStream
import kotlin.system.exitProcess

/**
 * Restore-on-death. adbd kills the helper when the transport drops, possibly before any
 * `finally` runs, which would leave the panel dark. So the helper starts a second
 * `app_process` that leaves the helper's session (`setsid`, otherwise some devices,
 * Samsung among them, kill it together with the parent) and then only reads its stdin.
 * Each byte from the parent is the current set of things to undo; end of file means the
 * parent is gone and the last set is undone.
 */
object CleanUp {
    const val RESTORE_PANEL = 1
    const val RESTORE_SHOW_TOUCHES = 2

    @JvmStatic
    fun main(args: Array<String>) {
        try {
            Os.setsid()
        } catch (e: Exception) {
            // Already a session leader, or not permitted: carry on in the parent's session.
        }
        var pending = 0
        try {
            while (true) {
                val b = System.`in`.read()
                if (b < 0) break
                pending = b
            }
        } catch (e: Exception) {
            // treated as end of file
        }
        restore(pending)
        exitProcess(0)
    }

    /** Also used by the helper itself on an orderly exit. */
    internal fun restore(mask: Int) {
        if (mask and RESTORE_SHOW_TOUCHES != 0) {
            Exec.run(listOf("settings", "put", "system", "show_touches", "0"))
        }
        // Only when the device is still awake: forcing "normal" on a sleeping device would
        // light the panel behind the keyguard's back.
        if (mask and RESTORE_PANEL != 0 && Power.isInteractive()) {
            PanelPower.set(true)
        }
    }

    /** Parent side: owns the child process and tells it what is pending. */
    internal class Child {
        private var process: Process? = null
        private var pipe: OutputStream? = null

        @Synchronized
        fun update(mask: Int) {
            if (process == null) {
                if (mask == 0) return
                start()
            }
            try {
                pipe?.write(mask)
                pipe?.flush()
            } catch (e: Exception) {
                ShellLog.w("cleanup process is gone", e)
                process = null
                pipe = null
            }
        }

        /** Orderly exit: nothing is pending any more, let the child end. */
        @Synchronized
        fun finish() {
            try {
                pipe?.write(0)
                pipe?.close()
            } catch (e: Exception) {
                // already gone
            }
            process = null
            pipe = null
        }

        private fun start() {
            try {
                val classpath = Os.getenv("CLASSPATH") ?: System.getProperty("java.class.path").orEmpty()
                val builder = ProcessBuilder("app_process", "/", CleanUp::class.java.name)
                    .redirectOutput(File("/dev/null"))
                    .redirectError(File("/dev/null"))
                builder.environment()["CLASSPATH"] = classpath
                val child = builder.start()
                process = child
                pipe = child.outputStream
            } catch (e: Exception) {
                ShellLog.w("cannot start cleanup process", e)
            }
        }
    }
}
