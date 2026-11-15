// SPDX-License-Identifier: GPL-3.0-or-later
// Technique after scrcpy's Device.setDisplayPower / wrappers/DisplayControl (Apache-2.0).
package org.tether.shell

import android.annotation.SuppressLint
import android.os.Build
import android.os.IBinder
import android.system.Os

/**
 * Switches the physical panel off and on while the device stays awake and interactive
 * (this is not sleep: the mirror keeps receiving frames).
 *
 * Primary path: hidden `SurfaceControl.setDisplayPowerMode(token, mode)` for every physical
 * display. Since Android 14 the display tokens come from
 * `com.android.server.display.DisplayControl`, a system_server class that is not on the
 * boot classpath; it is loaded from SYSTEMSERVERCLASSPATH with its JNI library.
 * Fallback (Android 15+): `cmd display power-off|power-on 0`.
 */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi", "BlockedPrivateApi")
internal object PanelPower {
    private const val MODE_OFF = 0
    private const val MODE_NORMAL = 2

    private val surfaceControl: Class<*> by lazy { Class.forName("android.view.SurfaceControl") }

    private val displayControl: Class<*> by lazy {
        val factory = Class.forName("com.android.internal.os.ClassLoaderFactory")
        val create = factory.getDeclaredMethod(
            "createClassLoader",
            String::class.java, String::class.java, String::class.java, ClassLoader::class.java,
            Int::class.javaPrimitiveType, Boolean::class.javaPrimitiveType, String::class.java,
        )
        val loader = create.invoke(
            null, Os.getenv("SYSTEMSERVERCLASSPATH"), null, null, ClassLoader.getSystemClassLoader(), 0, true, null,
        ) as ClassLoader
        val cls = loader.loadClass("com.android.server.display.DisplayControl")
        // Bind the class's native methods: Runtime.loadLibrary0(Class, String) resolves the
        // library in the class loader of the given class.
        val load = Runtime::class.java.getDeclaredMethod("loadLibrary0", Class::class.java, String::class.java)
        load.isAccessible = true
        load.invoke(Runtime.getRuntime(), cls, "android_servers")
        cls
    }

    private fun tokens(): List<IBinder> {
        // Some vendor builds kept the Android 13 methods on SurfaceControl.
        val holder = try {
            surfaceControl.getMethod("getPhysicalDisplayIds")
            surfaceControl
        } catch (e: NoSuchMethodException) {
            displayControl
        }
        val ids = holder.getMethod("getPhysicalDisplayIds").invoke(null) as LongArray
        val getToken = holder.getMethod("getPhysicalDisplayToken", Long::class.javaPrimitiveType)
        return ids.toList().mapNotNull { getToken.invoke(null, it) as IBinder? }
    }

    /** Which path is usable: "surfacecontrol", "cmd" or null. Does not change the panel. */
    fun probe(): String? {
        try {
            surfaceControl.getMethod("setDisplayPowerMode", IBinder::class.java, Int::class.javaPrimitiveType)
            if (tokens().isNotEmpty()) return "surfacecontrol"
            ShellLog.w("no physical display tokens")
        } catch (t: Throwable) {
            ShellLog.w("display token path unavailable", t)
        }
        return if (Build.VERSION.SDK_INT >= 35) "cmd" else null
    }

    /** Returns the path that worked, or null. */
    fun set(on: Boolean): String? {
        try {
            val method = surfaceControl.getMethod("setDisplayPowerMode", IBinder::class.java, Int::class.javaPrimitiveType)
            val list = tokens()
            if (list.isNotEmpty()) {
                for (token in list) method.invoke(null, token, if (on) MODE_NORMAL else MODE_OFF)
                return "surfacecontrol"
            }
        } catch (t: Throwable) {
            ShellLog.w("setDisplayPowerMode failed", t)
        }
        if (Build.VERSION.SDK_INT >= 35) {
            val result = Exec.run(listOf("cmd", "display", if (on) "power-on" else "power-off", "0"))
            if (result.ok) return "cmd"
            ShellLog.w("cmd display power failed: ${result.output.trim()}")
        }
        return null
    }
}
