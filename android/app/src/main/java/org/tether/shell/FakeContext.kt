// SPDX-License-Identifier: GPL-3.0-or-later
// Technique after scrcpy's FakeContext.java (Apache-2.0); own implementation.
package org.tether.shell

import android.annotation.SuppressLint
import android.content.AttributionSource
import android.content.ContentResolver
import android.content.Context
import android.content.ContextWrapper
import android.content.IContentProvider
import android.os.Binder
import android.os.Process

/**
 * The system context with the identity system_server expects from uid 2000. The plain
 * system context says its package is "android", which is rejected for the shell uid
 * ("package android does not belong to uid 2000"); this wrapper answers
 * `com.android.shell` everywhere a package or attribution is asked for.
 */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi")
internal class FakeContext private constructor(base: Context) : ContextWrapper(base) {

    private val resolver: ContentResolver = ShellContentResolver(this)

    override fun getPackageName(): String = Workarounds.SHELL_PACKAGE

    override fun getOpPackageName(): String = Workarounds.SHELL_PACKAGE

    override fun getAttributionSource(): AttributionSource =
        AttributionSource.Builder(Process.SHELL_UID).setPackageName(Workarounds.SHELL_PACKAGE).build()

    /** The default device (Android 14 virtual-device API). */
    override fun getDeviceId(): Int = 0

    override fun getApplicationContext(): Context = this

    override fun createPackageContext(packageName: String?, flags: Int): Context = this

    override fun getContentResolver(): ContentResolver = resolver

    /**
     * Managers created by the system context keep that context in `mContext` and send its
     * package ("android") with every binder call. For the ones we use that check the
     * package against the calling uid, swap the field for this context:
     * `clipboard` and Samsung's `semclipboard` (One UI routes the clipboard through it),
     * `activity` (Android 16 package/uid checks behind other managers).
     */
    override fun getSystemService(name: String): Any? {
        val service = super.getSystemService(name) ?: return null
        if (name == CLIPBOARD_SERVICE || name == "semclipboard" || name == ACTIVITY_SERVICE) {
            try {
                var cls: Class<*>? = service.javaClass
                while (cls != null) {
                    val field = try {
                        cls.getDeclaredField("mContext")
                    } catch (e: NoSuchFieldException) {
                        null
                    }
                    if (field != null) {
                        field.isAccessible = true
                        field.set(service, this)
                        break
                    }
                    cls = cls.superclass
                }
            } catch (t: Throwable) {
                ShellLog.w("cannot patch context of $name", t)
            }
        }
        return service
    }

    /**
     * ContentResolver whose providers come from `IActivityManager.getContentProviderExternal`,
     * the entry the `settings` and `content` shell commands use; the normal path would ask
     * for a provider on behalf of package "android". The methods below are the hidden
     * abstract ones of ContentResolver (absent from android.jar, hence no `override`); they
     * override at runtime by name and signature and are kept from R8 by the keep rule.
     */
    @Suppress("unused", "UNUSED_PARAMETER")
    private class ShellContentResolver(context: Context) : ContentResolver(context) {
        private val token = Binder()

        protected fun acquireProvider(c: Context, name: String): IContentProvider? = try {
            val amClass = Class.forName("android.app.ActivityManager")
            val am = amClass.getDeclaredMethod("getService").invoke(null)
            val method = am.javaClass.getMethod(
                "getContentProviderExternal",
                String::class.java, Int::class.javaPrimitiveType, android.os.IBinder::class.java, String::class.java,
            )
            val holder = method.invoke(am, name, 0, token, null)
            if (holder == null) {
                null
            } else {
                val field = holder.javaClass.getDeclaredField("provider")
                field.isAccessible = true
                field.get(holder) as IContentProvider?
            }
        } catch (t: Throwable) {
            ShellLog.w("content provider $name unavailable", t)
            null
        }

        fun releaseProvider(icp: IContentProvider?): Boolean = false

        protected fun acquireUnstableProvider(c: Context, name: String): IContentProvider? = null

        fun releaseUnstableProvider(icp: IContentProvider?): Boolean = false

        fun unstableProviderDied(icp: IContentProvider?) {}
    }

    companion object {
        @Volatile
        private var instance: FakeContext? = null

        /** Valid after [Workarounds.apply] created the activity thread. */
        @Synchronized
        fun get(): FakeContext = instance ?: FakeContext(Workarounds.systemContext()).also { instance = it }
    }
}
