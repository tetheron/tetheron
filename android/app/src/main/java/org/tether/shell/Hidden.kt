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

    /** Hidden `InputManager.injectInputEvent(event, mode)`; shell holds INJECT_EVENTS. Display 0 unless [setDisplayId] was used. */
    fun inject(event: InputEvent, mode: Int = MODE_ASYNC): Boolean =
        try {
            injectMethod.invoke(manager, event, mode) as Boolean
        } catch (e: java.lang.reflect.InvocationTargetException) {
            throw e.targetException
        }

    private val setDisplayId: Method by lazy {
        InputEvent::class.java.getMethod("setDisplayId", Int::class.javaPrimitiveType)
    }

    /** Hidden `InputEvent.setDisplayId`: the display whose focused window (keys) or content (pointer) gets it. */
    fun setDisplayId(event: InputEvent, displayId: Int) {
        setDisplayId.invoke(event, displayId)
    }

    /** Hidden `MotionEvent.setActionButton`, required for BUTTON_PRESS / BUTTON_RELEASE. */
    fun setActionButton(event: MotionEvent, button: Int) {
        setActionButton.invoke(event, button)
    }
}

/** Own (non-mirror) virtual displays for app streaming, and what runs on them. */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi", "BlockedPrivateApi")
internal object AppDisplays {
    // android.hardware.display.DisplayManager.VIRTUAL_DISPLAY_FLAG_*; the hidden ones by value.
    private const val FLAG_PUBLIC = 1 shl 0
    private const val FLAG_PRESENTATION = 1 shl 1
    private const val FLAG_OWN_CONTENT_ONLY = 1 shl 3
    private const val FLAG_SUPPORTS_TOUCH = 1 shl 6
    private const val FLAG_DESTROY_CONTENT_ON_REMOVAL = 1 shl 8
    private const val FLAG_TRUSTED = 1 shl 10
    private const val FLAG_OWN_DISPLAY_GROUP = 1 shl 11
    private const val FLAG_ALWAYS_UNLOCKED = 1 shl 12
    private const val FLAG_TOUCH_FEEDBACK_DISABLED = 1 shl 13
    private const val FLAG_OWN_FOCUS = 1 shl 14
    private const val FLAG_DEVICE_DISPLAY_GROUP = 1 shl 15

    /**
     * scrcpy's Android 14 set without two flags, both on purpose:
     * - SHOULD_SHOW_SYSTEM_DECORATIONS: with it One UI puts a DeX-like launcher and a second
     *   navigation bar on the display. Without it the display is empty until an app starts.
     * - ROTATES_WITH_CONTENT: the display would rotate when an app asks for landscape while
     *   the frames keep the display's physical orientation, which the desktop would have to
     *   undo for video and input. An app window has the shape the desktop gave it instead;
     *   a fixed-orientation app is letterboxed by the system.
     * TRUSTED + OWN_FOCUS give the display its own focused window, so keys sent to it do not
     * disturb the phone's foreground app; DESTROY_CONTENT_ON_REMOVAL removes its tasks with it
     * instead of moving them to the (possibly locked) phone screen.
     */
    const val FLAGS = FLAG_PUBLIC or FLAG_PRESENTATION or FLAG_OWN_CONTENT_ONLY or FLAG_SUPPORTS_TOUCH or
        FLAG_DESTROY_CONTENT_ON_REMOVAL or FLAG_TRUSTED or FLAG_OWN_DISPLAY_GROUP or FLAG_ALWAYS_UNLOCKED or
        FLAG_TOUCH_FEEDBACK_DISABLED or FLAG_OWN_FOCUS or FLAG_DEVICE_DISPLAY_GROUP

    const val IME_POLICY_LOCAL = 0
    const val IME_POLICY_FALLBACK_DISPLAY = 1
    const val IME_POLICY_HIDE = 2

    private val manager: android.hardware.display.DisplayManager by lazy {
        // Hidden constructor; with the fake context the display is owned by com.android.shell.
        val ctor = android.hardware.display.DisplayManager::class.java
            .getDeclaredConstructor(android.content.Context::class.java)
        ctor.isAccessible = true
        ctor.newInstance(FakeContext.get())
    }

    fun create(name: String, width: Int, height: Int, dpi: Int, surface: Surface?): VirtualDisplay =
        manager.createVirtualDisplay(name, width, height, dpi, surface, FLAGS)
            ?: throw IllegalStateException("createVirtualDisplay returned null")

    /** `IWindowManager.setDisplayImePolicy(displayId, policy)`. */
    fun setImePolicy(displayId: Int, policy: Int) {
        val wm = Services.windowManager
        wm.javaClass.getMethod("setDisplayImePolicy", Int::class.javaPrimitiveType, Int::class.javaPrimitiveType)
            .invoke(wm, displayId, policy)
    }
}

/** Task queries through IActivityTaskManager (what `am stack list` uses). */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi", "BlockedPrivateApi")
internal object Tasks {
    class Root(val taskId: Int, val displayId: Int, val visible: Boolean, val children: Int, val packages: Set<String>)

    private val atm: Any by lazy {
        Class.forName("android.app.ActivityTaskManager").getDeclaredMethod("getService").invoke(null)!!
    }

    private fun field(obj: Any, name: String): Any? {
        var cls: Class<*>? = obj.javaClass
        while (cls != null) {
            try {
                return cls.getDeclaredField(name).apply { isAccessible = true }.get(obj)
            } catch (e: NoSuchFieldException) {
                cls = cls.superclass
            }
        }
        return null
    }

    private fun convert(info: Any): Root {
        val packages = HashSet<String>()
        (field(info, "childTaskNames") as? Array<*>)?.forEach { name ->
            (name as? String)?.substringBefore('/')?.takeIf { it.isNotEmpty() }?.let(packages::add)
        }
        for (key in listOf("baseActivity", "topActivity")) {
            (field(info, key) as? android.content.ComponentName)?.let { packages += it.packageName }
        }
        return Root(
            taskId = field(info, "taskId") as? Int ?: -1,
            displayId = field(info, "displayId") as? Int ?: -1,
            visible = field(info, "visible") as? Boolean ?: (field(info, "isVisible") as? Boolean ?: true),
            children = (field(info, "childTaskIds") as? IntArray)?.size ?: 0,
            packages = packages,
        )
    }

    /** Root tasks on one display. Throws when the hidden call is missing or denied. */
    fun onDisplay(displayId: Int): List<Root> {
        val list = atm.javaClass.getMethod("getAllRootTaskInfosOnDisplay", Int::class.javaPrimitiveType)
            .invoke(atm, displayId) as List<*>
        return list.filterNotNull().map(::convert)
    }

    fun all(): List<Root> {
        val list = atm.javaClass.getMethod("getAllRootTaskInfos").invoke(atm) as List<*>
        return list.filterNotNull().map(::convert)
    }

    fun moveToDisplay(taskId: Int, displayId: Int) {
        atm.javaClass.getMethod("moveRootTaskToDisplay", Int::class.javaPrimitiveType, Int::class.javaPrimitiveType)
            .invoke(atm, taskId, displayId)
    }
}

/** Starting apps as the shell uid on a given display. */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi", "BlockedPrivateApi")
internal object Apps {
    private const val USER_CURRENT = -2

    fun launchIntent(packageName: String): android.content.Intent? {
        val pm = FakeContext.get().packageManager
        val intent = pm.getLaunchIntentForPackage(packageName) ?: pm.getLeanbackLaunchIntentForPackage(packageName)
        return intent?.addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
    }

    /**
     * Launches [packageName]'s launcher activity on [displayId]. Returns "" or a ShellResult
     * error. Primary path: `IActivityManager.startActivityAsUser` with
     * `ActivityOptions.setLaunchDisplayId`; fallback: `am start --display`.
     */
    fun start(packageName: String, displayId: Int): String {
        if (!PACKAGE_NAME.matches(packageName)) return "bad_request: package"
        val intent = try {
            launchIntent(packageName)
        } catch (t: Throwable) {
            ShellLog.w("launch intent lookup failed", t)
            null
        } ?: return "not_found: $packageName has no launcher activity"
        try {
            val options = android.app.ActivityOptions.makeBasic().setLaunchDisplayId(displayId).toBundle()
            val am = Class.forName("android.app.ActivityManager").getDeclaredMethod("getService").invoke(null)!!
            val method = am.javaClass.methods.first { it.name == "startActivityAsUser" && it.parameterTypes.size == 11 }
            // (caller, callingPackage, intent, resolvedType, resultTo, resultWho, requestCode,
            //  startFlags, profilerInfo, options, userId)
            val code = method.invoke(
                am, null, Workarounds.SHELL_PACKAGE, intent, null, null, null, 0, 0, null, options, USER_CURRENT,
            ) as Int
            // ActivityManager.START_SUCCESS..START_DELIVERED_TO_TOP are 0..3; errors are negative.
            if (code >= 0) return ""
            ShellLog.w("startActivityAsUser returned $code, trying am start")
        } catch (t: Throwable) {
            ShellLog.w("startActivityAsUser failed, trying am start", t)
        }
        val component = intent.component ?: return "internal: no component"
        val result = Exec.run(
            listOf(
                "am", "start", "--display", displayId.toString(),
                "-a", "android.intent.action.MAIN", "-c", "android.intent.category.LAUNCHER",
                "-n", component.flattenToShortString(),
            ),
        )
        return if (result.ok && !result.output.contains("Error")) "" else "internal: ${result.output.trim().lines().lastOrNull().orEmpty()}"
    }

    val PACKAGE_NAME = Regex("[A-Za-z0-9_.]{1,255}")
}
