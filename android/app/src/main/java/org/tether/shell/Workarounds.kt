// SPDX-License-Identifier: GPL-3.0-or-later
// Technique after scrcpy's Workarounds.java (Apache-2.0); own implementation.
package org.tether.shell

import android.annotation.SuppressLint
import android.app.Application
import android.app.Instrumentation
import android.content.Context
import android.content.pm.ApplicationInfo

/**
 * Makes a bare `app_process` look enough like an app for framework managers to work:
 * an ActivityThread that is not attached to system_server, with a configuration
 * controller, a bound application for package `com.android.shell` and an Application
 * object. Every step is separate; a failed step is recorded and the rest still runs.
 *
 * Must run on the thread that owns the main looper (ActivityThread creates a Handler)
 * and before the first system-context use.
 */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi")
internal object Workarounds {
    const val SHELL_PACKAGE = "com.android.shell"

    private var activityThreadClass: Class<*>? = null
    private var activityThread: Any? = null

    /** Names of the steps that threw, for the start-up log line. */
    val failed = ArrayList<String>()

    fun apply() {
        step("activity_thread") {
            val cls = Class.forName("android.app.ActivityThread")
            val ctor = cls.getDeclaredConstructor()
            ctor.isAccessible = true
            val thread = ctor.newInstance()
            field(cls, "sCurrentActivityThread").set(null, thread)
            field(cls, "mSystemThread").setBoolean(thread, true)
            activityThreadClass = cls
            activityThread = thread
        }
        // One UI: DisplayManagerGlobal.getDisplayInfo() reads
        // ActivityThread.currentActivityThread().getConfiguration(), which dereferences
        // mConfigurationController. Has to exist before getSystemContext() is called.
        step("configuration_controller") {
            val cls = Class.forName("android.app.ConfigurationController")
            val internal = Class.forName("android.app.ActivityThreadInternal")
            val ctor = cls.getDeclaredConstructor(internal)
            ctor.isAccessible = true
            field(threadClass(), "mConfigurationController").set(activityThread, ctor.newInstance(activityThread))
        }
        // Code that asks "which package am I" (ActivityThread.currentPackageName) gets the
        // shell package, which is the one uid 2000 is allowed to claim.
        step("app_info") {
            val cls = Class.forName("android.app.ActivityThread\$AppBindData")
            val ctor = cls.getDeclaredConstructor()
            ctor.isAccessible = true
            val data = ctor.newInstance()
            val info = ApplicationInfo()
            info.packageName = SHELL_PACKAGE
            field(cls, "appInfo").set(data, info)
            field(threadClass(), "mBoundApplication").set(activityThread, data)
        }
        step("app_context") {
            val app = Instrumentation.newApplication(Application::class.java, FakeContext.get())
            field(threadClass(), "mInitialApplication").set(activityThread, app)
        }
    }

    /** `ActivityThread.getSystemContext()`: package "android", which FakeContext then disguises. */
    fun systemContext(): Context {
        val method = threadClass().getDeclaredMethod("getSystemContext")
        method.isAccessible = true
        return method.invoke(activityThread) as Context
    }

    private fun threadClass(): Class<*> = activityThreadClass ?: throw IllegalStateException("no ActivityThread")

    private fun field(cls: Class<*>, name: String) = cls.getDeclaredField(name).apply { isAccessible = true }

    private inline fun step(name: String, block: () -> Unit) {
        try {
            block()
        } catch (t: Throwable) {
            failed += name
            ShellLog.w("workaround $name failed", t)
        }
    }
}
