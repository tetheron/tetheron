// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.core

import android.Manifest
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Environment
import androidx.core.app.NotificationManagerCompat

/**
 * Runtime-permission and special-access checks the Milestone 2 features depend on.
 * Pure queries; the UI requests, the capability list reads.
 */
object Permissions {
    val MESSAGES = arrayOf(
        Manifest.permission.READ_SMS,
        Manifest.permission.SEND_SMS,
        Manifest.permission.RECEIVE_SMS,
        Manifest.permission.RECEIVE_MMS,
        Manifest.permission.RECEIVE_WAP_PUSH,
    )
    val CONTACTS = arrayOf(Manifest.permission.READ_CONTACTS)
    val PHONE_STATE = arrayOf(Manifest.permission.READ_PHONE_STATE)
    val PHOTOS = arrayOf(Manifest.permission.READ_MEDIA_IMAGES, Manifest.permission.READ_MEDIA_VIDEO)

    fun granted(context: Context, permission: String): Boolean =
        context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    fun allGranted(context: Context, permissions: Array<String>): Boolean = permissions.all { granted(context, it) }

    /** `messages` capability: reading and sending SMS. Receive permissions are nice-to-have only. */
    fun messages(context: Context): Boolean =
        granted(context, Manifest.permission.READ_SMS) && granted(context, Manifest.permission.SEND_SMS)

    fun contacts(context: Context): Boolean = granted(context, Manifest.permission.READ_CONTACTS)
    fun phoneState(context: Context): Boolean = granted(context, Manifest.permission.READ_PHONE_STATE)
    fun photos(context: Context): Boolean =
        granted(context, Manifest.permission.READ_MEDIA_IMAGES) && granted(context, Manifest.permission.READ_MEDIA_VIDEO)

    /** Location is only used for the Wi-Fi SSID; never requested by onboarding. */
    fun location(context: Context): Boolean =
        granted(context, Manifest.permission.ACCESS_FINE_LOCATION) || granted(context, Manifest.permission.ACCESS_COARSE_LOCATION)

    fun notificationListener(context: Context): Boolean =
        NotificationManagerCompat.getEnabledListenerPackages(context).contains(context.packageName)

    fun notificationPolicy(context: Context): Boolean =
        context.getSystemService(NotificationManager::class.java)?.isNotificationPolicyAccessGranted == true

    fun fullScreenIntent(context: Context): Boolean =
        context.getSystemService(NotificationManager::class.java)?.canUseFullScreenIntent() == true

    fun allFilesAccess(): Boolean = Environment.isExternalStorageManager()
}
