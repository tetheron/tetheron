// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Handler
import android.os.Looper

/**
 * Phone clipboard as the shell uid (which may read it in the background). Uses the real
 * ClipboardManager on the fake context, so the framework fills in package, user and
 * device id itself; on One UI this also covers the SemClipboardManager detour.
 * Text only. Must be constructed on the main-looper thread: listener callbacks are
 * delivered through it.
 */
internal class ClipboardBridge(context: Context, private val onChanged: (String) -> Unit) {
    private val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    private val handler = Handler(Looper.getMainLooper())

    @Volatile
    private var watching = false
    private var registered = false

    /** Last text we put there or reported; a change notification with the same text is our own echo. */
    @Volatile
    private var lastText: String? = null

    private val listener = ClipboardManager.OnPrimaryClipChangedListener {
        if (!watching) return@OnPrimaryClipChangedListener
        val text = read() ?: return@OnPrimaryClipChangedListener
        if (text.isEmpty() || text == lastText) return@OnPrimaryClipChangedListener
        lastText = text
        onChanged(text)
    }

    /** A real read; throws nothing, false when the service refuses the shell identity. */
    fun probe(): Boolean = try {
        manager.hasPrimaryClip()
        manager.primaryClip
        true
    } catch (t: Throwable) {
        ShellLog.w("clipboard unavailable", t)
        false
    }

    fun watch(on: Boolean) {
        watching = on
        handler.post {
            try {
                if (on && !registered) {
                    manager.addPrimaryClipChangedListener(listener)
                    registered = true
                } else if (!on && registered) {
                    manager.removePrimaryClipChangedListener(listener)
                    registered = false
                }
            } catch (t: Throwable) {
                ShellLog.w("clipboard listener change failed", t)
            }
        }
    }

    fun read(): String? = try {
        val clip = manager.primaryClip
        if (clip == null || clip.itemCount == 0) null else clip.getItemAt(0).text?.toString()
    } catch (t: Throwable) {
        ShellLog.w("clipboard read failed", t)
        null
    }

    /**
     * Sets the clip. Skipped when it already holds [text] (keyboards keep a clipboard
     * history and would fill up with duplicates).
     */
    fun set(text: String): Boolean = try {
        lastText = text
        if (read() != text) manager.setPrimaryClip(ClipData.newPlainText(null, text))
        true
    } catch (t: Throwable) {
        ShellLog.w("clipboard write failed", t)
        false
    }

    fun setLater(text: String, delayMs: Long) {
        handler.postDelayed({ set(text) }, delayMs)
    }
}
