// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

/**
 * The helper has no app context and its only reader is the daemon holding the
 * `adb shell` pipe, so it logs to stderr, one line per message:
 * `tether-helper: <I|W|E> <text>`. (TLog needs the app's BuildConfig and logcat.)
 */
internal object ShellLog {
    private const val PREFIX = "tether-helper: "

    fun i(msg: String) = line("I", msg)

    fun w(msg: String, t: Throwable? = null) = line("W", if (t != null) "$msg: ${describe(t)}" else msg)

    fun e(msg: String, t: Throwable? = null) {
        line("E", if (t != null) "$msg: ${describe(t)}" else msg)
        if (t != null) {
            for (frame in root(t).stackTrace.take(8)) line("E", "    at $frame")
        }
    }

    /** Class and message of the innermost cause; reflection wraps everything in InvocationTargetException. */
    fun describe(t: Throwable): String {
        val r = root(t)
        return "${r.javaClass.name}: ${r.message}"
    }

    private fun root(t: Throwable): Throwable {
        var cur = t
        while (cur.cause != null && cur.cause !== cur) cur = cur.cause!!
        return cur
    }

    @Synchronized
    private fun line(level: String, msg: String) {
        System.err.println(PREFIX + level + " " + msg.replace('\n', ' '))
        System.err.flush()
    }
}
