// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import android.hardware.display.VirtualDisplay
import android.os.SystemClock
import android.view.Surface

/** What a [MirrorSession] encodes: the phone's own screen, or a display made for one app. */
internal interface CaptureTarget {
    /** Display that receives this mirror's input. Valid once [attach] has run. */
    val displayId: Int

    /** True when the display changes by itself (rotation, fold) and needs the window listener. */
    val followsDisplay: Boolean

    /** Size, rotation and density of the captured display as input coordinates see it. */
    fun display(): DisplayState?

    /** Points the display's content at [surface], which has [size]. Called once per encoder run. */
    fun attach(surface: Surface, size: Size)

    fun detach()

    /** Polled about twice a second while encoding. A non-null value ends the mirror with that reason. */
    fun poll(): String? = null

    fun release()
}

/** Display 0, through a fresh mirror display per encoder run. */
internal class MainDisplayTarget : CaptureTarget {
    private var mirror: VirtualDisplay? = null

    override val displayId = 0
    override val followsDisplay = true

    override fun display(): DisplayState? = Displays.info(0)

    override fun attach(surface: Surface, size: Size) {
        mirror = Displays.createMirror("tether-mirror", size.width, size.height, 0, surface)
    }

    override fun detach() {
        mirror?.release()
        mirror = null
    }

    override fun release() = detach()
}

/**
 * A virtual display of its own for one app. The display lives as long as the mirror;
 * encoder restarts only swap its surface, so the app keeps running across a resize.
 * Its size is always the encoded size (no scaling stage), so input needs no mapping.
 */
internal class AppDisplayTarget(
    private val name: String,
    width: Int,
    height: Int,
    dpi: Int,
    /** Whether task visibility can be read on this build; without it `app_closed` is never reported. */
    private val canWatchTasks: Boolean,
) : CaptureTarget {
    @Volatile private var requested = DisplayState(width, height, 0, dpi)
    private var actual: DisplayState? = null
    private var display: VirtualDisplay? = null

    @Volatile private var id = -1
    @Volatile private var launched = false
    private var emptyPolls = 0
    private var lastActivity = 0L

    /** "local", "hide", "fallback" (keyboard on the phone screen) once the display exists. */
    @Volatile var imePolicy = ""
        private set

    override val displayId: Int get() = id
    override val followsDisplay = false

    override fun display(): DisplayState = requested

    fun resize(width: Int, height: Int, dpi: Int) {
        requested = DisplayState(width, height, 0, if (dpi > 0) dpi else requested.dpi)
    }

    /** From now on an empty display means the app is gone. */
    fun markLaunched() {
        emptyPolls = 0
        launched = true
    }

    override fun attach(surface: Surface, size: Size) {
        val want = requested
        // The encoder may have rounded or capped the size; keep the layout density in step.
        val dpi = Geometry.scaleDpi(want.dpi, want.width, size.width)
        val target = DisplayState(size.width, size.height, 0, dpi)
        val existing = display
        if (existing == null) {
            val created = AppDisplays.create(name, size.width, size.height, dpi, surface)
            display = created
            id = created.display.displayId
            // The user types on the PC keyboard; injected keys reach the focused view without
            // an input method. HIDE keeps the soft keyboard off both the app window (LOCAL
            // would cover half of it) and the phone's own screen (the default, FALLBACK,
            // pops it up there, lighting up a phone that may lie locked on the desk).
            imePolicy = try {
                AppDisplays.setImePolicy(id, AppDisplays.IME_POLICY_HIDE)
                "hide"
            } catch (t: Throwable) {
                ShellLog.w("setDisplayImePolicy(hide) failed on display $id, keyboard stays on the phone screen", t)
                "fallback"
            }
        } else {
            if (actual != target) existing.resize(size.width, size.height, dpi)
            existing.surface = surface
        }
        actual = target
    }

    override fun detach() {
        try {
            display?.surface = null
        } catch (t: Throwable) {
            // display already gone
        }
    }

    override fun poll(): String? {
        val now = SystemClock.uptimeMillis()
        // Its own display group has its own idle timer; keep it from dozing off under the user.
        if (now - lastActivity > 4_000) {
            lastActivity = now
            try {
                Power.userActivity(id)
            } catch (t: Throwable) {
                // not fatal
            }
        }
        if (Displays.info(id) == null) return "display_removed"
        if (!launched || !canWatchTasks) return null
        val visible = try {
            Tasks.onDisplay(id).any { it.visible && it.children > 0 }
        } catch (t: Throwable) {
            return null
        }
        // Activity transitions leave the display without a visible task for a moment; only a
        // display that stays empty counts.
        emptyPolls = if (visible) 0 else emptyPolls + 1
        return if (emptyPolls >= EMPTY_POLLS) "app_closed" else null
    }

    override fun release() {
        // DESTROY_CONTENT_ON_REMOVAL: the tasks on it go with it.
        display?.release()
        display = null
    }

    private companion object {
        const val EMPTY_POLLS = 3
    }
}
