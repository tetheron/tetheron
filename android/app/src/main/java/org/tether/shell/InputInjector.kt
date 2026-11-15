// SPDX-License-Identifier: GPL-3.0-or-later
// Pointer bookkeeping and the mouse button sequence follow scrcpy's Controller /
// PointersState (Apache-2.0); own implementation.
package org.tether.shell

import android.os.SystemClock
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import org.tether.proto.v1.InputAction
import org.tether.proto.v1.InputEvent
import org.tether.proto.v1.InputKey
import org.tether.proto.v1.InputScroll
import org.tether.proto.v1.InputTouch

/**
 * Turns `InputEvent` records into injected events on one display. Coordinates arrive in
 * frame pixels and are injected in that display's pixels. For the main display that is
 * display 0 itself, never the mirror display (which leaves some UI unclickable); for an
 * app display every event, keys included, carries its display id, and the display's own
 * focus (OWN_FOCUS) receives the keys. Used from the mirror's input thread only.
 */
internal class InputInjector(
    /** Display the events go to; read per event because an app display gets its id late. */
    private val displayId: () -> Int,
    private val clipboard: ClipboardBridge?,
    /** Called after an injected POWER/WAKEUP key-up, which re-lights a panel we forced off. */
    private val onWakeKey: () -> Unit,
) {
    private class Pointer(val remoteId: Int, val localId: Int) {
        var x = 0f
        var y = 0f
        var pressure = 0f
        var up = false
    }

    private val pointers = ArrayList<Pointer>()
    private var lastTouchDown = 0L
    private var mouseButtons = 0
    private var failures = 0

    /**
     * A real injection: KEYCODE_UNKNOWN key-up, which no window acts on. The permission
     * check (INJECT_EVENTS, plus the extra developer toggle some vendors add) happens
     * before dispatch, so a SecurityException shows up here.
     */
    fun probe(): Boolean = try {
        val now = SystemClock.uptimeMillis()
        Injector.inject(
            KeyEvent(
                now, now, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_UNKNOWN, 0, 0,
                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, InputDevice.SOURCE_KEYBOARD,
            ),
        )
        true
    } catch (t: Throwable) {
        ShellLog.w("input injection unavailable", t)
        false
    }

    fun handle(event: InputEvent, geometry: FrameGeometry?) {
        try {
            when {
                event.touch != null -> touch(event.touch, geometry)
                event.key != null -> key(event.key)
                event.scroll != null -> scroll(event.scroll, geometry)
                event.text != null -> text(event.text.text)
                event.paste != null -> paste(event.paste.text, restore = false)
            }
        } catch (t: Throwable) {
            // One bad event must not end the mirror; do not flood the log either.
            if (failures++ < 5) ShellLog.w("input event failed", t)
        }
    }

    /** Lifts everything still down; called when the mirror ends. */
    fun reset() {
        if (pointers.isEmpty() && mouseButtons == 0) return
        try {
            cancel()
        } catch (t: Throwable) {
            // best effort
        }
    }

    // ---- touch and mouse -----------------------------------------------------------------

    private fun touch(t: InputTouch, geometry: FrameGeometry?) {
        val point = Geometry.toDisplay(t.x, t.y, t.frame_w, t.frame_h, geometry) ?: return
        val now = SystemClock.uptimeMillis()
        when (t.action) {
            InputAction.INPUT_ACTION_HOVER -> {
                hover(point, now)
                return
            }
            InputAction.INPUT_ACTION_CANCEL -> {
                cancel()
                return
            }
            InputAction.INPUT_ACTION_DOWN, InputAction.INPUT_ACTION_UP, InputAction.INPUT_ACTION_MOVE -> {}
            else -> return
        }
        // A mouse that moves with no button held is a hover, whatever the sender called it.
        if (t.mouse && t.action == InputAction.INPUT_ACTION_MOVE && mouseButtons == 0) {
            hover(point, now)
            return
        }

        val buttons = when {
            !t.mouse -> 0
            t.action == InputAction.INPUT_ACTION_DOWN && t.buttons == 0 -> MotionEvent.BUTTON_PRIMARY
            else -> t.buttons
        }
        val index = pointerIndex(t.pointer_id)
        if (index < 0) return // more than MAX_POINTERS fingers
        val pointer = pointers[index]
        pointer.x = point[0]
        pointer.y = point[1]
        val isUp = t.action == InputAction.INPUT_ACTION_UP
        pointer.pressure = if (isUp) 0f else if (t.pressure > 0f) t.pressure.coerceAtMost(1f) else 1f
        // A mouse pointer only leaves the screen when its last button is released.
        pointer.up = isUp && (!t.mouse || buttons == 0)

        val count = pointers.size
        val props = Array(count) { i ->
            MotionEvent.PointerProperties().apply {
                id = pointers[i].localId
                toolType = if (t.mouse) MotionEvent.TOOL_TYPE_MOUSE else MotionEvent.TOOL_TYPE_FINGER
            }
        }
        val coords = Array(count) { i ->
            MotionEvent.PointerCoords().apply {
                x = pointers[i].x
                y = pointers[i].y
                pressure = pointers[i].pressure
            }
        }
        pointers.removeAll { it.up }

        val source = if (t.mouse) InputDevice.SOURCE_MOUSE else InputDevice.SOURCE_TOUCHSCREEN
        var action = when (t.action) {
            InputAction.INPUT_ACTION_DOWN -> MotionEvent.ACTION_DOWN
            InputAction.INPUT_ACTION_UP -> MotionEvent.ACTION_UP
            else -> MotionEvent.ACTION_MOVE
        }
        if (count == 1) {
            if (action == MotionEvent.ACTION_DOWN && (!t.mouse || mouseButtons == 0)) lastTouchDown = now
        } else if (action == MotionEvent.ACTION_DOWN) {
            action = MotionEvent.ACTION_POINTER_DOWN or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
        } else if (action == MotionEvent.ACTION_UP) {
            action = MotionEvent.ACTION_POINTER_UP or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
        }

        if (!t.mouse) {
            motion(now, action, count, props, coords, 0, source, 0)
            return
        }
        // Mouse buttons need the sequence apps such as Chrome expect: DOWN then BUTTON_PRESS
        // for the first button, BUTTON_PRESS alone for further ones, BUTTON_RELEASE for each
        // release and UP after the last.
        val previous = mouseButtons
        mouseButtons = buttons
        when (t.action) {
            InputAction.INPUT_ACTION_DOWN -> {
                val pressed = buttons and previous.inv()
                if (previous == 0) motion(now, MotionEvent.ACTION_DOWN, count, props, coords, buttons, source, 0)
                if (pressed != 0) motion(now, MotionEvent.ACTION_BUTTON_PRESS, count, props, coords, buttons, source, pressed)
            }
            InputAction.INPUT_ACTION_UP -> {
                val released = previous and buttons.inv()
                if (released != 0) motion(now, MotionEvent.ACTION_BUTTON_RELEASE, count, props, coords, buttons, source, released)
                if (buttons == 0) motion(now, MotionEvent.ACTION_UP, count, props, coords, 0, source, 0)
            }
            else -> motion(now, MotionEvent.ACTION_MOVE, count, props, coords, buttons, source, 0)
        }
    }

    private fun hover(point: FloatArray, now: Long) {
        val props = arrayOf(MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_MOUSE })
        val coords = arrayOf(MotionEvent.PointerCoords().apply { x = point[0]; y = point[1] })
        motion(now, MotionEvent.ACTION_HOVER_MOVE, 1, props, coords, 0, InputDevice.SOURCE_MOUSE, 0, downTime = now)
    }

    private fun cancel() {
        val count = pointers.size
        val wasMouse = mouseButtons != 0
        mouseButtons = 0
        if (count == 0) return
        val props = Array(count) { i ->
            MotionEvent.PointerProperties().apply {
                id = pointers[i].localId
                toolType = if (wasMouse) MotionEvent.TOOL_TYPE_MOUSE else MotionEvent.TOOL_TYPE_FINGER
            }
        }
        val coords = Array(count) { i -> MotionEvent.PointerCoords().apply { x = pointers[i].x; y = pointers[i].y } }
        pointers.clear()
        val source = if (wasMouse) InputDevice.SOURCE_MOUSE else InputDevice.SOURCE_TOUCHSCREEN
        motion(SystemClock.uptimeMillis(), MotionEvent.ACTION_CANCEL, count, props, coords, 0, source, 0)
    }

    /** Index of the pointer with this remote id, allocating the lowest free local id; -1 when full. */
    private fun pointerIndex(remoteId: Int): Int {
        val existing = pointers.indexOfFirst { it.remoteId == remoteId }
        if (existing >= 0) return existing
        if (pointers.size >= MAX_POINTERS) return -1
        val localId = (0 until MAX_POINTERS).first { id -> pointers.none { it.localId == id } }
        pointers += Pointer(remoteId, localId)
        return pointers.size - 1
    }

    private fun motion(
        now: Long,
        action: Int,
        count: Int,
        props: Array<MotionEvent.PointerProperties>,
        coords: Array<MotionEvent.PointerCoords>,
        buttons: Int,
        source: Int,
        actionButton: Int,
        downTime: Long = lastTouchDown,
    ) {
        val event = MotionEvent.obtain(downTime, now, action, count, props, coords, 0, buttons, 1f, 1f, 0, 0, source, 0)
        try {
            if (actionButton != 0) Injector.setActionButton(event, actionButton)
            send(event)
        } finally {
            event.recycle()
        }
    }

    private fun scroll(s: InputScroll, geometry: FrameGeometry?) {
        val point = Geometry.toDisplay(s.x, s.y, s.frame_w, s.frame_h, geometry) ?: return
        val now = SystemClock.uptimeMillis()
        val props = arrayOf(MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_MOUSE })
        val coords = arrayOf(
            MotionEvent.PointerCoords().apply {
                x = point[0]
                y = point[1]
                setAxisValue(MotionEvent.AXIS_HSCROLL, s.hscroll)
                setAxisValue(MotionEvent.AXIS_VSCROLL, s.vscroll)
            },
        )
        motion(now, MotionEvent.ACTION_SCROLL, 1, props, coords, 0, InputDevice.SOURCE_MOUSE, 0, downTime = now)
    }

    // ---- keys and text -------------------------------------------------------------------

    private fun key(k: InputKey) {
        val action = when (k.action) {
            InputAction.INPUT_ACTION_DOWN -> KeyEvent.ACTION_DOWN
            InputAction.INPUT_ACTION_UP -> KeyEvent.ACTION_UP
            else -> return
        }
        injectKey(action, k.keycode, k.repeat, k.meta_state)
        if (action == KeyEvent.ACTION_UP && (k.keycode == KeyEvent.KEYCODE_POWER || k.keycode == KeyEvent.KEYCODE_WAKEUP)) {
            onWakeKey()
        }
    }

    private fun injectKey(action: Int, keycode: Int, repeat: Int, meta: Int) {
        val now = SystemClock.uptimeMillis()
        send(
            KeyEvent(
                now, now, action, keycode, repeat, meta,
                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, InputDevice.SOURCE_KEYBOARD,
            ),
        )
    }

    private fun send(event: android.view.InputEvent) {
        val id = displayId()
        if (id < 0) return // app display not created yet
        if (id != 0) Injector.setDisplayId(event, id)
        Injector.inject(event)
    }

    /**
     * Committed text. Characters the virtual key map can produce are typed as key events;
     * if any character cannot (most non-Latin text, emoji), the whole string goes through
     * the clipboard and a paste key instead, and the previous clip is put back afterwards.
     */
    private fun text(text: String) {
        if (text.isEmpty()) return
        val map = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD)
        val events = ArrayList<KeyEvent>()
        for (ch in text) {
            val forChar = map.getEvents(charArrayOf(ch))
            if (forChar == null) {
                paste(text, restore = true)
                return
            }
            events += forChar
        }
        for (e in events) send(e)
    }

    private fun paste(text: String, restore: Boolean) {
        val clip = clipboard ?: return
        val previous = if (restore) clip.read() else null
        if (!clip.set(text)) return
        injectKey(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_PASTE, 0, 0)
        injectKey(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_PASTE, 0, 0)
        if (restore && previous != null && previous != text) clip.setLater(previous, PASTE_RESTORE_DELAY_MS)
    }

    private companion object {
        const val MAX_POINTERS = 10

        /** The focused app reads the clip asynchronously after the paste key; give it time. */
        const val PASTE_RESTORE_DELAY_MS = 700L
    }
}
