// SPDX-License-Identifier: GPL-3.0-or-later
// Hidden-API call sites follow scrcpy's wrappers/ (Apache-2.0); own implementation.
package org.tether.shell

import android.annotation.SuppressLint
import android.hardware.display.VirtualDisplay
import android.os.Binder
import android.os.IBinder
import android.os.IInterface
import android.os.Parcel
import android.os.SystemClock
import android.view.InputEvent
import android.view.MotionEvent
import android.view.Surface
import java.lang.reflect.InvocationHandler
import java.lang.reflect.Method
import java.lang.reflect.Proxy

/** Binder services reached without a manager object. */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi")
internal object Services {
    fun binder(name: String): IBinder {
        val method = Class.forName("android.os.ServiceManager").getDeclaredMethod("getService", String::class.java)
        return method.invoke(null, name) as IBinder? ?: throw IllegalStateException("no service $name")
    }

    private fun iface(service: String, type: String): Any =
        Class.forName("$type\$Stub").getMethod("asInterface", IBinder::class.java).invoke(null, binder(service))!!

    val windowManager: Any by lazy { iface("window", "android.view.IWindowManager") }
    val powerManager: Any by lazy { iface("power", "android.os.IPowerManager") }
}

internal data class DisplayState(val width: Int, val height: Int, val rotation: Int, val dpi: Int) {
    val size: Size get() = Size(width, height)
}

@SuppressLint("PrivateApi", "DiscouragedPrivateApi", "BlockedPrivateApi")
internal object Displays {
    private val global: Any by lazy {
        Class.forName("android.hardware.display.DisplayManagerGlobal").getDeclaredMethod("getInstance").invoke(null)!!
    }

    /**
     * Logical (already rotated) size, rotation and density of a display from the hidden
     * `DisplayManagerGlobal.getDisplayInfo`. Needs the configuration-controller workaround
     * on One UI. Null when the display does not exist.
     */
    fun info(displayId: Int = 0): DisplayState? {
        val info = global.javaClass.getMethod("getDisplayInfo", Int::class.javaPrimitiveType).invoke(global, displayId)
            ?: return null
        val cls = info.javaClass
        return DisplayState(
            width = cls.getDeclaredField("logicalWidth").getInt(info),
            height = cls.getDeclaredField("logicalHeight").getInt(info),
            rotation = cls.getDeclaredField("rotation").getInt(info),
            dpi = cls.getDeclaredField("logicalDensityDpi").getInt(info),
        )
    }

    /**
     * The hidden static `DisplayManager.createVirtualDisplay(name, w, h, displayIdToMirror,
     * surface)`: a display that mirrors an existing one at the requested size. The
     * SurfaceControl display-token path that older releases needed no longer exists on
     * Android 14+, so there is no fallback; failure means "no mirroring on this build".
     */
    fun createMirror(name: String, width: Int, height: Int, displayId: Int, surface: Surface): VirtualDisplay {
        val method = android.hardware.display.DisplayManager::class.java.getMethod(
            "createVirtualDisplay",
            String::class.java, Int::class.javaPrimitiveType, Int::class.javaPrimitiveType,
            Int::class.javaPrimitiveType, Surface::class.java,
        )
        return method.invoke(null, name, width, height, displayId, surface) as VirtualDisplay
    }
}

/**
 * Display-change notifications through `IWindowManager.registerDisplayWindowListener`.
 * (`DisplayManager.DisplayListener` did not fire for shell on several Android 14/15 builds.)
 *
 * `IDisplayWindowListener` is hidden and grew methods in Android 16; a Stub subclass
 * compiled against an older shape dies with AbstractMethodError on a binder thread. So
 * no Stub is used at all: the object handed to the window manager is a dynamic proxy of the
 * interface whose `asBinder()` returns a plain Binder, and every incoming transaction,
 * whatever method it is, only means "something about a display changed". The receiver
 * re-reads the display state and compares.
 */
@SuppressLint("PrivateApi")
internal class DisplayWatcher(private val onChange: () -> Unit) {
    private val binder = object : Binder() {
        override fun onTransact(code: Int, data: Parcel, reply: Parcel?, flags: Int): Boolean {
            if (code in IBinder.FIRST_CALL_TRANSACTION..IBinder.LAST_CALL_TRANSACTION) {
                try {
                    onChange()
                } catch (t: Throwable) {
                    ShellLog.w("display change handler failed", t)
                }
                // The interface is oneway; answer politely if a caller ever waits.
                reply?.writeNoException()
                return true
            }
            return super.onTransact(code, data, reply, flags)
        }
    }
    private var proxy: Any? = null

    fun register(): Boolean = try {
        val type = Class.forName("android.view.IDisplayWindowListener")
        val handler = InvocationHandler { self: Any, method: Method, args: Array<Any?>? ->
            when (method.name) {
                "asBinder" -> binder
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                "toString" -> "TetherDisplayListener"
                else -> {
                    // Local (non-binder) delivery; not expected, same meaning.
                    onChange()
                    null
                }
            }
        }
        val listener = Proxy.newProxyInstance(type.classLoader, arrayOf(type, IInterface::class.java), handler)
        val wm = Services.windowManager
        wm.javaClass.getMethod("registerDisplayWindowListener", type).invoke(wm, listener)
        proxy = listener
        true
    } catch (t: Throwable) {
        ShellLog.w("registerDisplayWindowListener failed", t)
        false
    }

    fun unregister() {
        val listener = proxy ?: return
        proxy = null
        try {
            val type = Class.forName("android.view.IDisplayWindowListener")
            val wm = Services.windowManager
            wm.javaClass.getMethod("unregisterDisplayWindowListener", type).invoke(wm, listener)
        } catch (t: Throwable) {
            ShellLog.w("unregisterDisplayWindowListener failed", t)
        }
    }
}

@SuppressLint("PrivateApi")
internal object Power {
    /** `IPowerManager.userActivity(displayId, time, event, flags)`: resets the screen timeout, does not wake. */
    fun userActivity(displayId: Int = 0) {
        val pm = Services.powerManager
        val method = pm.javaClass.getMethod(
            "userActivity",
            Int::class.javaPrimitiveType, Long::class.javaPrimitiveType,
            Int::class.javaPrimitiveType, Int::class.javaPrimitiveType,
        )
        method.invoke(pm, displayId, SystemClock.uptimeMillis(), 0, 0)
    }

    /** True when display 0 is on from the power manager's point of view (awake, not dozing). */
    fun isInteractive(): Boolean = try {
        val pm = Services.powerManager
        try {
            pm.javaClass.getMethod("isDisplayInteractive", Int::class.javaPrimitiveType).invoke(pm, 0) as Boolean
        } catch (e: NoSuchMethodException) {
            pm.javaClass.getMethod("isInteractive").invoke(pm) as Boolean
        }
    } catch (t: Throwable) {
        ShellLog.w("isInteractive failed", t)
        true
    }
}

@SuppressLint("PrivateApi", "DiscouragedPrivateApi", "BlockedPrivateApi")
internal object Injector {
    const val MODE_ASYNC = 0

    private val manager: Any by lazy {
        FakeContext.get().getSystemService(android.content.Context.INPUT_SERVICE)
            ?: throw IllegalStateException("no input service")
    }
    private val injectMethod: Method by lazy {
        manager.javaClass.getMethod("injectInputEvent", InputEvent::class.java, Int::class.javaPrimitiveType)
    }
    private val setActionButton: Method by lazy {
        MotionEvent::class.java.getMethod("setActionButton", Int::class.javaPrimitiveType)
    }

    /** Hidden `InputManager.injectInputEvent(event, mode)`; shell holds INJECT_EVENTS. Targets display 0. */
    fun inject(event: InputEvent, mode: Int = MODE_ASYNC): Boolean =
        try {
            injectMethod.invoke(manager, event, mode) as Boolean
        } catch (e: java.lang.reflect.InvocationTargetException) {
            throw e.targetException
        }

    /** Hidden `MotionEvent.setActionButton`, required for BUTTON_PRESS / BUTTON_RELEASE. */
    fun setActionButton(event: MotionEvent, button: Int) {
        setActionButton.invoke(event, button)
    }
}
