// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui.onboarding

import android.content.Intent
import androidx.compose.ui.res.stringResource
import androidx.core.net.toUri
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Message
import androidx.compose.material.icons.filled.BatteryChargingFull
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.RadioButtonUnchecked
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.PhoneAndroid
import androidx.compose.material.icons.filled.TaskAlt
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import org.tether.android.R
import org.tether.android.core.Permissions
import org.tether.android.core.TLog
import org.tether.android.ui.PlatformChecks
import org.tether.android.ui.components.InfoCard
import org.tether.android.ui.components.StepScaffold
import org.tether.android.ui.rememberResumeTick

@Composable
fun WelcomeScreen(onNext: () -> Unit) {
    StepScaffold(
        title = stringResource(R.string.onboarding_welcome_title),
        icon = Icons.Filled.Link,
        body = stringResource(R.string.onboarding_welcome_body),
        primaryLabel = stringResource(R.string.onboarding_welcome_start),
        onPrimary = onNext,
    )
}

@Composable
fun NotificationPermissionScreen(onNext: () -> Unit, onBack: () -> Unit) {
    val context = LocalContext.current
    val tick = rememberResumeTick()
    var granted by remember(tick) { mutableStateOf(PlatformChecks.postNotificationsGranted(context)) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted = it }
    StepScaffold(
        title = stringResource(R.string.onboarding_notif_perm_title),
        icon = Icons.Filled.Notifications,
        body = stringResource(R.string.onboarding_notif_perm_body),
        primaryLabel = stringResource(if (granted) R.string.common_continue else R.string.onboarding_notif_perm_allow),
        onPrimary = { if (granted) onNext() else launcher.launch(android.Manifest.permission.POST_NOTIFICATIONS) },
        secondaryLabel = if (granted) null else stringResource(R.string.common_skip_for_now),
        onSecondary = if (granted) null else onNext,
        onBack = onBack,
    ) {
        if (granted) Text(stringResource(R.string.onboarding_notif_perm_granted), color = MaterialTheme.colorScheme.primary)
    }
}

@Composable
fun NotificationAccessScreen(onNext: () -> Unit, onBack: () -> Unit) {
    val context = LocalContext.current
    val tick = rememberResumeTick()
    val enabled = remember(tick) { PlatformChecks.notificationListenerEnabled(context) }
    val sideloaded = remember { PlatformChecks.isSideloaded(context) }
    var attempted by remember { mutableStateOf(false) }

    StepScaffold(
        title = stringResource(R.string.onboarding_notif_access_title),
        icon = Icons.Filled.NotificationsActive,
        body = stringResource(R.string.onboarding_notif_access_body),
        primaryLabel = stringResource(if (enabled) R.string.common_continue else R.string.onboarding_notif_access_open),
        onPrimary = {
            if (enabled) onNext() else {
                attempted = true
                openListenerSettings(context)
            }
        },
        secondaryLabel = if (enabled) null else stringResource(R.string.common_skip_for_now),
        onSecondary = if (enabled) null else onNext,
        onBack = onBack,
    ) {
        if (enabled) {
            Text(stringResource(R.string.onboarding_notif_access_on), color = MaterialTheme.colorScheme.primary)
        } else if (sideloaded) {
            InfoCard(
                title = stringResource(
                    if (attempted) R.string.onboarding_notif_access_restricted_title_attempted
                    else R.string.onboarding_notif_access_restricted_title,
                ),
                lines = listOf(
                    stringResource(R.string.onboarding_notif_access_restricted_step1),
                    stringResource(R.string.onboarding_notif_access_restricted_step2),
                    stringResource(R.string.onboarding_notif_access_restricted_step3),
                    stringResource(R.string.onboarding_notif_access_restricted_step4),
                ),
            )
            Spacer(Modifier.height(12.dp))
            Text(
                stringResource(R.string.onboarding_notif_access_restricted_note),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}


private fun openListenerSettings(context: android.content.Context) {
    val intent = Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    try {
        context.startActivity(intent)
    } catch (e: Exception) {
        TLog.w("Onboarding", "cannot open notification listener settings", e)
        runCatching { context.startActivity(Intent(Settings.ACTION_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
    }
}

@Composable
fun BatteryOptimizationScreen(onNext: () -> Unit, onBack: () -> Unit) {
    val context = LocalContext.current
    val tick = rememberResumeTick()
    val ignoring = remember(tick) { PlatformChecks.ignoringBatteryOptimizations(context) }
    StepScaffold(
        title = stringResource(R.string.onboarding_battery_title),
        icon = Icons.Filled.BatteryChargingFull,
        body = stringResource(R.string.onboarding_battery_body),
        primaryLabel = stringResource(if (ignoring) R.string.common_continue else R.string.onboarding_battery_allow),
        onPrimary = {
            if (ignoring) onNext() else {
                @Suppress("BatteryLife")
                val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, "package:${context.packageName}".toUri())
                try {
                    context.startActivity(intent)
                } catch (e: Exception) {
                    runCatching { context.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)) }
                }
            }
        },
        secondaryLabel = if (ignoring) null else stringResource(R.string.common_skip_for_now),
        onSecondary = if (ignoring) null else onNext,
        onBack = onBack,
    ) {
        if (ignoring) Text(stringResource(R.string.onboarding_battery_off), color = MaterialTheme.colorScheme.primary)
    }
}

@Composable
fun SamsungTipScreen(onNext: () -> Unit, onBack: () -> Unit) {
    StepScaffold(
        title = stringResource(R.string.onboarding_samsung_title),
        icon = Icons.Filled.PhoneAndroid,
        body = stringResource(R.string.onboarding_samsung_body),
        primaryLabel = stringResource(R.string.common_continue),
        onPrimary = onNext,
        onBack = onBack,
    ) {
        InfoCard(
            title = stringResource(R.string.onboarding_samsung_card_title),
            lines = listOf(
                stringResource(R.string.onboarding_samsung_step1),
                stringResource(R.string.onboarding_samsung_step2),
                stringResource(R.string.onboarding_samsung_step3),
                stringResource(R.string.onboarding_samsung_step4),
            ),
        )
    }
}

@Composable
fun DoneScreen(onFinish: () -> Unit) {
    StepScaffold(
        title = stringResource(R.string.onboarding_done_title),
        icon = Icons.Filled.TaskAlt,
        body = stringResource(R.string.onboarding_done_body),
        primaryLabel = stringResource(R.string.onboarding_done_open),
        onPrimary = onFinish,
    )
}

// ---- Milestone 2 steps ------------------------------------------------------------------

/** Messages & contacts: READ/SEND/RECEIVE SMS, MMS, WAP push, READ_CONTACTS, READ_PHONE_STATE. */
@Composable
fun MessagesContactsScreen(onNext: () -> Unit, onBack: () -> Unit) {
    val context = LocalContext.current
    val tick = rememberResumeTick()
    var messages by remember(tick) { mutableStateOf(Permissions.messages(context)) }
    var contacts by remember(tick) { mutableStateOf(Permissions.contacts(context)) }
    var phone by remember(tick) { mutableStateOf(Permissions.phoneState(context)) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        messages = Permissions.messages(context)
        contacts = Permissions.contacts(context)
        phone = Permissions.phoneState(context)
    }
    val all = messages && contacts && phone
    StepScaffold(
        title = stringResource(R.string.onboarding_messages_title),
        icon = Icons.AutoMirrored.Filled.Message,
        body = stringResource(R.string.onboarding_messages_body),
        primaryLabel = stringResource(if (all) R.string.common_continue else R.string.onboarding_messages_allow),
        onPrimary = {
            if (all) onNext() else launcher.launch(Permissions.MESSAGES + Permissions.CONTACTS + Permissions.PHONE_STATE)
        },
        secondaryLabel = if (all) null else stringResource(R.string.common_skip_for_now),
        onSecondary = if (all) null else onNext,
        onBack = onBack,
    ) {
        PermissionStatus(stringResource(R.string.onboarding_messages_perm_messages), messages)
        PermissionStatus(stringResource(R.string.onboarding_messages_perm_contacts), contacts)
        PermissionStatus(stringResource(R.string.onboarding_messages_perm_phone), phone)
        Spacer(Modifier.height(12.dp))
        Text(
            stringResource(R.string.onboarding_messages_note),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** Photos & files: READ_MEDIA_IMAGES / READ_MEDIA_VIDEO for the gallery; files need nothing extra. */
@Composable
fun PhotosFilesScreen(onNext: () -> Unit, onBack: () -> Unit) {
    val context = LocalContext.current
    val tick = rememberResumeTick()
    var photos by remember(tick) { mutableStateOf(Permissions.photos(context)) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        photos = Permissions.photos(context)
    }
    StepScaffold(
        title = stringResource(R.string.onboarding_photos_title),
        icon = Icons.Filled.PhotoLibrary,
        body = stringResource(R.string.onboarding_photos_body),
        primaryLabel = stringResource(if (photos) R.string.common_continue else R.string.onboarding_photos_allow),
        onPrimary = { if (photos) onNext() else launcher.launch(Permissions.PHOTOS) },
        secondaryLabel = if (photos) null else stringResource(R.string.common_skip_for_now),
        onSecondary = if (photos) null else onNext,
        onBack = onBack,
    ) {
        PermissionStatus(stringResource(R.string.onboarding_photos_perm_photos), photos)
        PermissionStatus(stringResource(R.string.onboarding_photos_perm_files), true, detail = stringResource(R.string.onboarding_photos_perm_files_detail))
    }
}

/** Calls (M3, ADR-0015): phone state, answer/end, call log, dialling, Bluetooth "nearby devices". */
@Composable
fun CallsScreen(onNext: () -> Unit, onBack: () -> Unit) {
    val context = LocalContext.current
    val tick = rememberResumeTick()
    var calls by remember(tick) { mutableStateOf(Permissions.calls(context)) }
    var log by remember(tick) { mutableStateOf(Permissions.callLog(context)) }
    var dial by remember(tick) { mutableStateOf(Permissions.callPhone(context)) }
    var bt by remember(tick) { mutableStateOf(Permissions.bluetooth(context)) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        calls = Permissions.calls(context)
        log = Permissions.callLog(context)
        dial = Permissions.callPhone(context)
        bt = Permissions.bluetooth(context)
    }
    val all = calls && log && dial && bt
    StepScaffold(
        title = stringResource(R.string.onboarding_calls_title),
        icon = Icons.Filled.Call,
        body = stringResource(R.string.onboarding_calls_body),
        primaryLabel = stringResource(if (all) R.string.common_continue else R.string.onboarding_calls_allow),
        onPrimary = { if (all) onNext() else launcher.launch(Permissions.CALLS + Permissions.BLUETOOTH) },
        secondaryLabel = if (all) null else stringResource(R.string.common_skip_for_now),
        onSecondary = if (all) null else onNext,
        onBack = onBack,
    ) {
        PermissionStatus(stringResource(R.string.onboarding_calls_perm_calls), calls, detail = if (calls) null else stringResource(R.string.onboarding_calls_perm_calls_detail))
        PermissionStatus(stringResource(R.string.onboarding_calls_perm_log), log)
        PermissionStatus(stringResource(R.string.onboarding_calls_perm_dial), dial)
        PermissionStatus(stringResource(R.string.onboarding_calls_perm_bt), bt, detail = if (bt) null else stringResource(R.string.onboarding_calls_perm_bt_detail))
        Spacer(Modifier.height(12.dp))
        Text(
            stringResource(R.string.onboarding_calls_note),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun PermissionStatus(label: String, granted: Boolean, detail: String? = null) {
    Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(
            if (granted) Icons.Filled.CheckCircle else Icons.Filled.RadioButtonUnchecked,
            contentDescription = null,
            tint = if (granted) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.width(12.dp))
        Column {
            Text(label, style = MaterialTheme.typography.bodyLarge)
            Text(detail ?: stringResource(if (granted) R.string.common_granted else R.string.common_not_granted), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}
