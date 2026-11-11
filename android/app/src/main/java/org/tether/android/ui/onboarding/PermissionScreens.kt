// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui.onboarding

import android.content.Intent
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
import org.tether.android.core.Permissions
import org.tether.android.core.TLog
import org.tether.android.ui.PlatformChecks
import org.tether.android.ui.components.InfoCard
import org.tether.android.ui.components.StepScaffold
import org.tether.android.ui.rememberResumeTick

@Composable
fun WelcomeScreen(onNext: () -> Unit) {
    StepScaffold(
        title = "Welcome to Tether",
        icon = Icons.Filled.Link,
        body = "Tether links this phone to your Linux PC over your local network. " +
            "Your notifications, battery level and replies travel directly between the two devices, " +
            "encrypted end to end, with no account and no cloud.\n\n" +
            "The next few steps grant the permissions Tether needs to run reliably in the background.",
        primaryLabel = "Get started",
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
        title = "Show a status notification",
        icon = Icons.Filled.Notifications,
        body = "Android requires a small, silent notification while Tether keeps the connection to your PC alive. " +
            "It is the only notification Tether itself will post, apart from pairing requests.",
        primaryLabel = if (granted) "Continue" else "Allow notifications",
        onPrimary = { if (granted) onNext() else launcher.launch(android.Manifest.permission.POST_NOTIFICATIONS) },
        secondaryLabel = if (granted) null else "Skip for now",
        onSecondary = if (granted) null else onNext,
        onBack = onBack,
    ) {
        if (granted) Text("Granted.", color = MaterialTheme.colorScheme.primary)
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
        title = "Notification access",
        icon = Icons.Filled.NotificationsActive,
        body = "To mirror notifications to your PC, Tether needs notification access. " +
            "Tap the button, find Tether in the list and turn it on.",
        primaryLabel = if (enabled) "Continue" else "Open notification access settings",
        onPrimary = {
            if (enabled) onNext() else {
                attempted = true
                openListenerSettings(context)
            }
        },
        secondaryLabel = if (enabled) null else "Skip for now",
        onSecondary = if (enabled) null else onNext,
        onBack = onBack,
    ) {
        if (enabled) {
            Text("Notification access is on.", color = MaterialTheme.colorScheme.primary)
        } else if (sideloaded) {
            InfoCard(
                title = if (attempted) "Toggle greyed out? Allow restricted settings first" else "Installed outside an app store?",
                lines = listOf(
                    "Long-press the Tether icon and open App info (or Settings → Apps → Tether).",
                    "Tap the ⋮ menu in the top-right corner.",
                    "Choose \"Allow restricted settings\" and confirm.",
                    "Come back here and open notification access again; the switch is now enabled.",
                ),
            )
            Spacer(Modifier.height(12.dp))
            Text(
                "Android 13+ hides notification access for sideloaded apps until you allow restricted settings. " +
                    "This is a one-time step.",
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
        title = "Stay connected in the background",
        icon = Icons.Filled.BatteryChargingFull,
        body = "Android may pause Tether when the screen is off, which breaks notification mirroring. " +
            "Exempting Tether from battery optimisation keeps the link to your PC alive. " +
            "Tether uses no wake locks and only wakes up when data arrives.",
        primaryLabel = if (ignoring) "Continue" else "Allow unrestricted battery use",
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
        secondaryLabel = if (ignoring) null else "Skip for now",
        onSecondary = if (ignoring) null else onNext,
        onBack = onBack,
    ) {
        if (ignoring) Text("Battery optimisation is off for Tether.", color = MaterialTheme.colorScheme.primary)
    }
}

@Composable
fun SamsungTipScreen(onNext: () -> Unit, onBack: () -> Unit) {
    StepScaffold(
        title = "One more step on Samsung",
        icon = Icons.Filled.PhoneAndroid,
        body = "One UI puts apps to sleep aggressively, even with battery optimisation off. " +
            "Add Tether to the \"Never sleeping apps\" list so it keeps running:",
        primaryLabel = "Continue",
        onPrimary = onNext,
        onBack = onBack,
    ) {
        InfoCard(
            title = "Settings → Battery",
            lines = listOf(
                "Open Settings → Battery (or Battery and device care → Battery).",
                "Tap \"Background usage limits\".",
                "Open \"Never sleeping apps\" and tap +.",
                "Select Tether and tap Add.",
            ),
        )
    }
}

@Composable
fun DoneScreen(onFinish: () -> Unit) {
    StepScaffold(
        title = "You're all set",
        icon = Icons.Filled.TaskAlt,
        body = "Tether is paired and running in the background. Notifications from this phone now appear on your PC, " +
            "and you can reply or dismiss them from there.\n\n" +
            "You can add more PCs, choose which apps are mirrored, or change the device name at any time.",
        primaryLabel = "Open Tether",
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
        title = "Messages and contacts",
        icon = Icons.AutoMirrored.Filled.Message,
        body = "Tether shows your SMS/MMS conversations on the PC and lets you reply from there. " +
            "Your Messages app stays the default; Tether only reads the threads and sends what you type. " +
            "Contacts give names to numbers, and phone state tells the PC which SIM has signal.",
        primaryLabel = if (all) "Continue" else "Allow messages and contacts",
        onPrimary = {
            if (all) onNext() else launcher.launch(Permissions.MESSAGES + Permissions.CONTACTS + Permissions.PHONE_STATE)
        },
        secondaryLabel = if (all) null else "Skip for now",
        onSecondary = if (all) null else onNext,
        onBack = onBack,
    ) {
        PermissionStatus("Messages (SMS/MMS)", messages)
        PermissionStatus("Contacts", contacts)
        PermissionStatus("Phone state (SIM and signal)", phone)
        Spacer(Modifier.height(12.dp))
        Text(
            "Read status is not synced back to the phone and Tether never deletes messages (see the Messages view on the PC).",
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
        title = "Photos and files",
        icon = Icons.Filled.PhotoLibrary,
        body = "Browse this phone's photos, screenshots and videos from the PC and drag them out, " +
            "and send files in both directions. Files from the PC land in Downloads/Tether. " +
            "Photo access is read-only; deleting from the PC always asks on the phone unless you grant all-files access in Settings.",
        primaryLabel = if (photos) "Continue" else "Allow photo and video access",
        onPrimary = { if (photos) onNext() else launcher.launch(Permissions.PHOTOS) },
        secondaryLabel = if (photos) null else "Skip for now",
        onSecondary = if (photos) null else onNext,
        onBack = onBack,
    ) {
        PermissionStatus("Photos and videos", photos)
        PermissionStatus("File transfer", true, detail = "No permission needed")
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
        title = "Calls",
        icon = Icons.Filled.Call,
        body = "See who is calling on your PC, answer, decline or hang up from there, dial numbers and browse your call history. " +
            "Call audio can play through the PC once it is paired with this phone over Bluetooth, like a car kit. " +
            "Tether never records calls.",
        primaryLabel = if (all) "Continue" else "Allow calls",
        onPrimary = { if (all) onNext() else launcher.launch(Permissions.CALLS + Permissions.BLUETOOTH) },
        secondaryLabel = if (all) null else "Skip for now",
        onSecondary = if (all) null else onNext,
        onBack = onBack,
    ) {
        PermissionStatus("Incoming and ongoing calls", calls, detail = if (calls) null else "Phone state and answering calls")
        PermissionStatus("Call history and caller numbers", log)
        PermissionStatus("Dial from the PC", dial)
        PermissionStatus("Bluetooth (nearby devices)", bt, detail = if (bt) null else "Lets the PC check that call audio is connected")
        Spacer(Modifier.height(12.dp))
        Text(
            "To hear calls on the PC, pair it with this phone over Bluetooth when the PC asks; you can do this later from Settings.",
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
            Text(detail ?: if (granted) "Granted" else "Not granted", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}
