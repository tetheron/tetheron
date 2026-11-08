// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.core

import android.util.Log

/**
 * Thin wrapper over [android.util.Log] so call sites stay short and the tag
 * prefix is uniform. Debug output is dropped in release builds.
 */
object TLog {
    private const val PREFIX = "Tether."
    private val debugEnabled = org.tether.android.BuildConfig.DEBUG

    fun d(tag: String, msg: String) {
        if (debugEnabled) Log.d(PREFIX + tag, msg)
    }

    fun i(tag: String, msg: String) {
        Log.i(PREFIX + tag, msg)
    }

    fun w(tag: String, msg: String, t: Throwable? = null) {
        if (t != null) Log.w(PREFIX + tag, msg, t) else Log.w(PREFIX + tag, msg)
    }

    fun e(tag: String, msg: String, t: Throwable? = null) {
        if (t != null) Log.e(PREFIX + tag, msg, t) else Log.e(PREFIX + tag, msg)
    }
}
