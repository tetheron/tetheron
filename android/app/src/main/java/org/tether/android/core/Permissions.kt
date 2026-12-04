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

    /** Milestone 3 calls (docs/reference/protocol.md "Calls"): state + control, numbers/history, dialling. */
    val CALLS = arrayOf(
        Manifest.permission.READ_PHONE_STATE,
        Manifest.permission.ANSWER_PHONE_CALLS,
        Manifest.permission.READ_CALL_LOG,
        Manifest.permission.CALL_PHONE,
    )

    /** "Nearby devices": identity/bond/HFP state, plus making the phone discoverable for pairing. */
    val BLUETOOTH = arrayOf(Manifest.permission.BLUETOOTH_CONNECT, Manifest.permission.BLUETOOTH_ADVERTISE)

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

    /** `calls` capability: call state (READ_PHONE_STATE) and answer/reject/hang up (ANSWER_PHONE_CALLS). */
    fun calls(context: Context): Boolean =
        granted(context, Manifest.permission.READ_PHONE_STATE) && granted(context, Manifest.permission.ANSWER_PHONE_CALLS)

    /** `calllog` capability; also what makes caller numbers visible without the companion InCallService. */
    fun callLog(context: Context): Boolean = granted(context, Manifest.permission.READ_CALL_LOG)

    /** `calls.dial` capability. */
    fun callPhone(context: Context): Boolean = granted(context, Manifest.permission.CALL_PHONE)

    /** `bluetooth` capability. */
    fun bluetooth(context: Context): Boolean = granted(context, Manifest.permission.BLUETOOTH_CONNECT)

    /** Needed only for ACTION_REQUEST_DISCOVERABLE during guided pairing. */
    fun bluetoothAdvertise(context: Context): Boolean = granted(context, Manifest.permission.BLUETOOTH_ADVERTISE)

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
