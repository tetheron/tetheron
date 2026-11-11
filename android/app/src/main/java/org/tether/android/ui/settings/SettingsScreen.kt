// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui.settings

import android.content.Intent
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import org.tether.android.AppGraph
import org.tether.android.BuildConfig
import org.tether.android.core.Permissions
import org.tether.android.service.TetherService
import org.tether.android.ui.rememberResumeTick

@Composable
fun SettingsScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val settings by AppGraph.settings.state.collectAsStateWithLifecycle()
    val identity by AppGraph.identityFlow.collectAsStateWithLifecycle()
    val running by AppGraph.engine.running.collectAsStateWithLifecycle()
    val tick = rememberResumeTick()
    var name by remember { mutableStateOf("") }
    LaunchedEffect(settings?.deviceName) { settings?.deviceName?.let { if (name.isEmpty()) name = it } }

    // Permission state re-read on every resume so toggling in system settings is reflected.
    var permTick by remember { mutableStateOf(0) }
    val permissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { permTick++ }
    val hasMessages = remember(tick, permTick) { Permissions.messages(context) }
    val hasContacts = remember(tick, permTick) { Permissions.contacts(context) }
    val hasPhotos = remember(tick, permTick) { Permissions.photos(context) }
    val hasPhoneState = remember(tick, permTick) { Permissions.phoneState(context) }
    val hasListener = remember(tick, permTick) { Permissions.notificationListener(context) }
    val hasPolicy = remember(tick, permTick) { Permissions.notificationPolicy(context) }
    val hasAllFiles = remember(tick, permTick) { Permissions.allFilesAccess() }
    val hasFullScreen = remember(tick, permTick) { Permissions.fullScreenIntent(context) }
    val hasCalls = remember(tick, permTick) { Permissions.calls(context) }
    val hasCallLog = remember(tick, permTick) { Permissions.callLog(context) }
    val hasBluetooth = remember(tick, permTick) { Permissions.bluetooth(context) }

    fun saveName() {
        val trimmed = name.trim()
        if (trimmed.isNotEmpty() && trimmed != settings?.deviceName) {
            scope.launch {
                AppGraph.settings.setDeviceName(trimmed)
                AppGraph.nsd.restart()
            }
        }
    }

    fun open(action: String, withPackage: Boolean = true) {
        val intent = Intent(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (withPackage) intent.data = "package:${context.packageName}".toUri()
        runCatching { context.startActivity(intent) }.onFailure {
            runCatching { context.startActivity(Intent(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Settings") },
                navigationIcon = { IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back") } },
            )
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(horizontal = 16.dp)
                .verticalScroll(rememberScrollState()),
        ) {
            Spacer(Modifier.height(8.dp))
            OutlinedTextField(
                value = name,
                onValueChange = { name = it },
                label = { Text("Device name") },
                supportingText = { Text("Shown on your PC and in network discovery. Takes effect on the next connection.") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { saveName() }),
                modifier = Modifier.fillMaxWidth(),
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = androidx.compose.foundation.layout.Arrangement.End) {
                TextButton(onClick = { saveName() }, enabled = name.trim().isNotEmpty() && name.trim() != settings?.deviceName) { Text("Save") }
            }
            HorizontalDivider()
            SwitchRow(
                title = "Run on boot",
                subtitle = "Start the background service after the phone restarts or Tether is updated",
                checked = settings?.runOnBoot ?: true,
            ) { v -> scope.launch { AppGraph.settings.setRunOnBoot(v) } }
            SwitchRow(
                title = "Include ongoing notifications",
                subtitle = "Also mirror persistent notifications such as downloads, navigation and running services",
                checked = settings?.includeOngoing ?: false,
            ) { v -> scope.launch { AppGraph.settings.setIncludeOngoing(v) } }

            HorizontalDivider()
            Spacer(Modifier.height(12.dp))
            Text("Features synced to your PC", style = MaterialTheme.typography.titleSmall)
            Text(
                "A switch that is off hides the feature from the PC on the next connection.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            SwitchRow(
                title = "Messages",
                subtitle = if (hasMessages) "SMS/MMS conversations and replies" else "Permission missing – tap to grant",
                checked = (settings?.syncMessages ?: true) && hasMessages,
                onTap = if (hasMessages) null else ({ permissionLauncher.launch(Permissions.MESSAGES + Permissions.PHONE_STATE) }),
            ) { v -> if (hasMessages) scope.launch { AppGraph.settings.setSyncMessages(v) } else permissionLauncher.launch(Permissions.MESSAGES + Permissions.PHONE_STATE) }
            SwitchRow(
                title = "Contacts",
                subtitle = if (hasContacts) "Names and photos for callers and messages" else "Permission missing – tap to grant",
                checked = (settings?.syncContacts ?: true) && hasContacts,
                onTap = if (hasContacts) null else ({ permissionLauncher.launch(Permissions.CONTACTS) }),
            ) { v -> if (hasContacts) scope.launch { AppGraph.settings.setSyncContacts(v) } else permissionLauncher.launch(Permissions.CONTACTS) }
            SwitchRow(
                title = "Media controls",
                subtitle = if (hasListener) "Now playing and playback controls on the PC" else "Needs notification access",
                checked = (settings?.syncMedia ?: true) && hasListener,
                onTap = if (hasListener) null else ({ open(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS, withPackage = false) }),
            ) { v -> if (hasListener) scope.launch { AppGraph.settings.setSyncMedia(v) } else open(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS, withPackage = false) }
            SwitchRow(
                title = "Photos",
                subtitle = if (hasPhotos) "Browse and copy photos, screenshots and videos" else "Permission missing – tap to grant",
                checked = (settings?.syncPhotos ?: true) && hasPhotos,
                onTap = if (hasPhotos) null else ({ permissionLauncher.launch(Permissions.PHOTOS) }),
            ) { v -> if (hasPhotos) scope.launch { AppGraph.settings.setSyncPhotos(v) } else permissionLauncher.launch(Permissions.PHOTOS) }
            SwitchRow(
                title = "Accept files automatically",
                subtitle = "Files from paired PCs are saved to Downloads/Tether without asking",
                checked = settings?.autoAcceptFiles ?: true,
            ) { v -> scope.launch { AppGraph.settings.setAutoAcceptFiles(v) } }
            SwitchRow(
                title = "Clipboard",
                subtitle = "Let the PC set this phone's clipboard; send yours from the Quick Settings tile",
                checked = settings?.clipboardEnabled ?: true,
            ) { v -> scope.launch { AppGraph.settings.setClipboardEnabled(v) } }
            SwitchRow(
                title = "Calls",
                subtitle = if (hasCalls) "Incoming call alerts, answer, decline, hang up, mute and dial from the PC" else "Permission missing – tap to grant",
                checked = (settings?.syncCalls ?: true) && hasCalls,
                onTap = if (hasCalls) null else ({ permissionLauncher.launch(Permissions.CALLS) }),
            ) { v -> if (hasCalls) scope.launch { AppGraph.settings.setSyncCalls(v) } else permissionLauncher.launch(Permissions.CALLS) }
            SwitchRow(
                title = "Call history",
                subtitle = if (hasCallLog) "Recent, missed and dialled calls on the PC" else "Permission missing – tap to grant",
                checked = (settings?.syncCallLog ?: true) && hasCallLog,
                onTap = if (hasCallLog) null else ({ permissionLauncher.launch(arrayOf(android.Manifest.permission.READ_CALL_LOG)) }),
            ) { v -> if (hasCallLog) scope.launch { AppGraph.settings.setSyncCallLog(v) } else permissionLauncher.launch(arrayOf(android.Manifest.permission.READ_CALL_LOG)) }
            SwitchRow(
                title = "Bluetooth for calls",
                subtitle = if (hasBluetooth) "Let the PC see this phone's Bluetooth pairing and call-audio status" else "Nearby devices permission missing – tap to grant",
                checked = (settings?.bluetoothEnabled ?: true) && hasBluetooth,
                onTap = if (hasBluetooth) null else ({ permissionLauncher.launch(Permissions.BLUETOOTH) }),
            ) { v -> if (hasBluetooth) scope.launch { AppGraph.settings.setBluetoothEnabled(v) } else permissionLauncher.launch(Permissions.BLUETOOTH) }
            LinkRow(
                title = "Make the PC the call audio device",
                subtitle = "Pair the PC in Bluetooth settings and keep it connected; Android then plays calls through the PC. " +
                    "Disconnect earbuds or other headsets if calls should go to the PC.",
            ) { open(Settings.ACTION_BLUETOOTH_SETTINGS, withPackage = false) }
            if (!hasPhoneState) {
                LinkRow(
                    title = "Signal and SIM status",
                    subtitle = "Grant phone-state permission to show signal bars and the carrier on the PC",
                ) { permissionLauncher.launch(Permissions.PHONE_STATE) }
            }

            HorizontalDivider()
            Spacer(Modifier.height(12.dp))
            Text("Special access", style = MaterialTheme.typography.titleSmall)
            LinkRow(
                title = "Do Not Disturb access",
                subtitle = if (hasPolicy) "Granted – the PC can change Do Not Disturb" else "Needed to change Do Not Disturb from the PC",
            ) { open(Settings.ACTION_NOTIFICATION_POLICY_ACCESS_SETTINGS, withPackage = false) }
            LinkRow(
                title = "Full-screen alerts",
                subtitle = if (hasFullScreen) "Granted – \"Find my phone\" shows over the lock screen" else "Needed so \"Find my phone\" can show over the lock screen",
            ) { open(Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT) }
            LinkRow(
                title = "All files access",
                subtitle = if (hasAllFiles) "Granted – photos deleted from the PC are removed without a prompt" else "Optional: lets the PC delete photos without a confirmation on the phone",
            ) { open(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION) }
            LinkRow(
                title = "Notification access",
                subtitle = if (hasListener) "Granted" else "Needed for notification mirroring and media controls",
            ) { open(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS, withPackage = false) }

            HorizontalDivider()
            Spacer(Modifier.height(12.dp))
            Text("Background service", style = MaterialTheme.typography.titleSmall)
            Spacer(Modifier.height(4.dp))
            Text(
                if (running) "Running (listening on port 7360)" else "Stopped",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(8.dp))
            OutlinedButton(onClick = { if (running) TetherService.stop(context) else TetherService.start(context) }) {
                Text(if (running) "Stop service" else "Start service")
            }
            Spacer(Modifier.height(20.dp))
            HorizontalDivider()
            Spacer(Modifier.height(12.dp))
            Text("This phone's device id", style = MaterialTheme.typography.titleSmall)
            Spacer(Modifier.height(4.dp))
            SelectionContainer {
                Text(
                    identity?.deviceId ?: "generating…",
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                )
            }
            Spacer(Modifier.height(4.dp))
            Text(
                "SHA-256 of this phone's TLS key. The PC shows the same value once paired.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(20.dp))
            Text(
                "Tether ${BuildConfig.VERSION_NAME} · protocol v1 · GPL-3.0-or-later",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(24.dp))
        }
    }
}

@Composable
private fun SwitchRow(title: String, subtitle: String, checked: Boolean, onTap: (() -> Unit)? = null, onChange: (Boolean) -> Unit) {
    val base = Modifier.fillMaxWidth()
    Row(
        (if (onTap != null) base.clickable(onClick = onTap) else base).padding(vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Switch(checked = checked, onCheckedChange = onChange)
    }
}

@Composable
private fun LinkRow(title: String, subtitle: String, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Icon(Icons.AutoMirrored.Filled.OpenInNew, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
