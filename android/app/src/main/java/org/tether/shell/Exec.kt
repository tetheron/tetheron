// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import java.io.File
import java.util.concurrent.TimeUnit

/** Runs one fixed command (argv array, no shell) and captures its output. */
internal object Exec {
    class Result(val exit: Int, val output: String) {
        val ok: Boolean get() = exit == 0
    }

    fun run(argv: List<String>, timeoutMs: Long = 15_000): Result = try {
        val process = ProcessBuilder(argv)
            .redirectErrorStream(true)
            .redirectInput(File("/dev/null"))
            .start()
        // Outputs here are small (a few kB at most, dumpsys package aside); read on a helper
        // thread so a command that hangs cannot block past the timeout.
        val sink = StringBuilder()
        val reader = Thread {
            try {
                process.inputStream.bufferedReader().use { r ->
                    val buf = CharArray(4096)
                    while (true) {
                        val n = r.read(buf)
                        if (n < 0) break
                        synchronized(sink) { sink.append(buf, 0, n) }
                    }
                }
            } catch (e: Exception) {
                // process killed
            }
        }
        reader.isDaemon = true
        reader.start()
        if (process.waitFor(timeoutMs, TimeUnit.MILLISECONDS)) {
            reader.join(1_000)
            Result(process.exitValue(), synchronized(sink) { sink.toString() })
        } else {
            process.destroyForcibly()
            Result(-1, "timeout")
        }
    } catch (e: Exception) {
        Result(-1, "${e.javaClass.simpleName}: ${e.message}")
    }
}
