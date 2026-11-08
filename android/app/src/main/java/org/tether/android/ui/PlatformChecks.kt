// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.PowerManager
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.core.app.NotificationManagerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver

object PlatformChecks {
    fun notificationListenerEnabled(context: Context): Boolean =
        NotificationManagerCompat.getEnabledListenerPackages(context).contains(context.packageName)

    fun postNotificationsGranted(context: Context): Boolean =
        context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    fun cameraGranted(context: Context): Boolean =
        context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

    fun ignoringBatteryOptimizations(context: Context): Boolean =
        context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)

    val isSamsung: Boolean get() = Build.MANUFACTURER.equals("samsung", ignoreCase = true)

    /**
     * True when the APK was not installed by an app store. Android 13+ then puts
     * notification access behind "Allow restricted settings" in App info.
     */
    fun isSideloaded(context: Context): Boolean = try {
        val installer = context.packageManager.getInstallSourceInfo(context.packageName).installingPackageName
        installer == null || installer !in KNOWN_STORES
    } catch (_: Exception) {
        true
    }

    private val KNOWN_STORES = setOf(
        "com.android.vending", "org.fdroid.fdroid", "org.fdroid.basic", "com.sec.android.app.samsungapps",
        "com.amazon.venezia", "com.huawei.appmarket", "com.aurora.store",
    )
}

/** Counter that increments on every ON_RESUME; key a `remember` on it to re-check system state. */
@Composable
fun rememberResumeTick(): Int {
    val owner = LocalLifecycleOwner.current
    var tick by remember { mutableIntStateOf(0) }
    DisposableEffect(owner) {
        val observer = LifecycleEventObserver { _, event -> if (event == Lifecycle.Event.ON_RESUME) tick++ }
        owner.lifecycle.addObserver(observer)
        onDispose { owner.lifecycle.removeObserver(observer) }
    }
    return tick
}
