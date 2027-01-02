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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import org.tether.android.AppGraph
import org.tether.android.BuildConfig
import org.tether.android.R
import org.tether.android.core.Permissions
import org.tether.android.features.update.UpdateOutcome
import org.tether.android.service.TetherService
import org.tether.android.transport.Protocol
import org.tether.android.ui.rememberResumeTick

@Composable
fun SettingsScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val settings by AppGraph.settings.state.collectAsStateWithLifecycle()
    val identity by AppGraph.identityFlow.collectAsStateWithLifecycle()
    val running by AppGraph.engine.running.collectAsStateWithLifecycle()
    val updateState by AppGraph.settings.updateState.collectAsStateWithLifecycle()
    val updateCheck = settings?.updateCheck ?: true
    val update = AppGraph.updates.available(updateCheck, updateState)
    var checking by remember { mutableStateOf(false) }
    var checked by remember { mutableStateOf<UpdateOutcome?>(null) }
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
                title = { Text(stringResource(R.string.settings_title)) },
                navigationIcon = { IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.common_back)) } },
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
                label = { Text(stringResource(R.string.settings_device_name)) },
                supportingText = { Text(stringResource(R.string.settings_device_name_hint)) },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { saveName() }),
                modifier = Modifier.fillMaxWidth(),
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = androidx.compose.foundation.layout.Arrangement.End) {
                TextButton(onClick = { saveName() }, enabled = name.trim().isNotEmpty() && name.trim() != settings?.deviceName) { Text(stringResource(R.string.settings_save)) }
            }
            HorizontalDivider()
            SwitchRow(
                title = stringResource(R.string.settings_run_on_boot),
                subtitle = stringResource(R.string.settings_run_on_boot_desc),
                checked = settings?.runOnBoot ?: true,
            ) { v -> scope.launch { AppGraph.settings.setRunOnBoot(v) } }
            SwitchRow(
                title = stringResource(R.string.settings_include_ongoing),
                subtitle = stringResource(R.string.settings_include_ongoing_desc),
                checked = settings?.includeOngoing ?: false,
            ) { v -> scope.launch { AppGraph.settings.setIncludeOngoing(v) } }
            SwitchRow(
                title = stringResource(R.string.settings_update_check),
                subtitle = stringResource(R.string.settings_update_check_desc),
                checked = updateCheck,
            ) { v -> scope.launch { AppGraph.settings.setUpdateCheck(v) } }
            if (update != null) {
                LinkRow(
                    title = stringResource(R.string.update_available, update.version),
                    subtitle = stringResource(R.string.update_open_release),
                ) { runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, update.url.toUri()).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) } }
            }
            if (updateCheck) {
                LinkRow(
                    title = stringResource(R.string.settings_update_check_now),
                    subtitle = if (checking) stringResource(R.string.settings_update_checking) else when (val outcome = checked) {
                        is UpdateOutcome.Available -> stringResource(R.string.update_available, outcome.version)
                        UpdateOutcome.UpToDate -> stringResource(R.string.settings_update_up_to_date)
                        UpdateOutcome.Failed -> stringResource(R.string.settings_update_failed)
                        null -> stringResource(R.string.settings_update_check_now_desc)
                    },
                    external = false,
                ) {
                    if (!checking) {
                        checking = true
                        scope.launch {
                            try {
                                checked = AppGraph.updates.checkNow()
                            } finally {
                                checking = false
                            }
                        }
                    }
                }
            }

            HorizontalDivider()
            Spacer(Modifier.height(12.dp))
            Text(stringResource(R.string.settings_features_title), style = MaterialTheme.typography.titleSmall)
            Text(
                stringResource(R.string.settings_features_hint),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            SwitchRow(
                title = stringResource(R.string.settings_messages),
                subtitle = stringResource(if (hasMessages) R.string.settings_messages_desc else R.string.settings_permission_missing),
                checked = (settings?.syncMessages ?: true) && hasMessages,
                onTap = if (hasMessages) null else ({ permissionLauncher.launch(Permissions.MESSAGES + Permissions.PHONE_STATE) }),
            ) { v -> if (hasMessages) scope.launch { AppGraph.settings.setSyncMessages(v) } else permissionLauncher.launch(Permissions.MESSAGES + Permissions.PHONE_STATE) }
            SwitchRow(
                title = stringResource(R.string.settings_contacts),
                subtitle = stringResource(if (hasContacts) R.string.settings_contacts_desc else R.string.settings_permission_missing),
                checked = (settings?.syncContacts ?: true) && hasContacts,
                onTap = if (hasContacts) null else ({ permissionLauncher.launch(Permissions.CONTACTS) }),
            ) { v -> if (hasContacts) scope.launch { AppGraph.settings.setSyncContacts(v) } else permissionLauncher.launch(Permissions.CONTACTS) }
            SwitchRow(
                title = stringResource(R.string.settings_media),
                subtitle = stringResource(if (hasListener) R.string.settings_media_desc else R.string.settings_media_needs_access),
                checked = (settings?.syncMedia ?: true) && hasListener,
                onTap = if (hasListener) null else ({ open(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS, withPackage = false) }),
            ) { v -> if (hasListener) scope.launch { AppGraph.settings.setSyncMedia(v) } else open(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS, withPackage = false) }
            SwitchRow(
                title = stringResource(R.string.settings_photos),
                subtitle = stringResource(if (hasPhotos) R.string.settings_photos_desc else R.string.settings_permission_missing),
                checked = (settings?.syncPhotos ?: true) && hasPhotos,
                onTap = if (hasPhotos) null else ({ permissionLauncher.launch(Permissions.PHOTOS) }),
            ) { v -> if (hasPhotos) scope.launch { AppGraph.settings.setSyncPhotos(v) } else permissionLauncher.launch(Permissions.PHOTOS) }
            SwitchRow(
                title = stringResource(R.string.settings_auto_accept),
                subtitle = stringResource(R.string.settings_auto_accept_desc),
                checked = settings?.autoAcceptFiles ?: true,
            ) { v -> scope.launch { AppGraph.settings.setAutoAcceptFiles(v) } }
            SwitchRow(
                title = stringResource(R.string.settings_clipboard),
                subtitle = stringResource(R.string.settings_clipboard_desc),
                checked = settings?.clipboardEnabled ?: true,
            ) { v -> scope.launch { AppGraph.settings.setClipboardEnabled(v) } }
            SwitchRow(
                title = stringResource(R.string.settings_calls),
                subtitle = stringResource(if (hasCalls) R.string.settings_calls_desc else R.string.settings_permission_missing),
                checked = (settings?.syncCalls ?: true) && hasCalls,
                onTap = if (hasCalls) null else ({ permissionLauncher.launch(Permissions.CALLS) }),
            ) { v -> if (hasCalls) scope.launch { AppGraph.settings.setSyncCalls(v) } else permissionLauncher.launch(Permissions.CALLS) }
            SwitchRow(
                title = stringResource(R.string.settings_call_log),
                subtitle = stringResource(if (hasCallLog) R.string.settings_call_log_desc else R.string.settings_permission_missing),
                checked = (settings?.syncCallLog ?: true) && hasCallLog,
                onTap = if (hasCallLog) null else ({ permissionLauncher.launch(arrayOf(android.Manifest.permission.READ_CALL_LOG)) }),
            ) { v -> if (hasCallLog) scope.launch { AppGraph.settings.setSyncCallLog(v) } else permissionLauncher.launch(arrayOf(android.Manifest.permission.READ_CALL_LOG)) }
            SwitchRow(
                title = stringResource(R.string.settings_bluetooth),
                subtitle = stringResource(if (hasBluetooth) R.string.settings_bluetooth_desc else R.string.settings_bluetooth_missing),
                checked = (settings?.bluetoothEnabled ?: true) && hasBluetooth,
                onTap = if (hasBluetooth) null else ({ permissionLauncher.launch(Permissions.BLUETOOTH) }),
            ) { v -> if (hasBluetooth) scope.launch { AppGraph.settings.setBluetoothEnabled(v) } else permissionLauncher.launch(Permissions.BLUETOOTH) }
            LinkRow(
                title = stringResource(R.string.settings_call_audio),
                subtitle = stringResource(R.string.settings_call_audio_desc),
            ) { open(Settings.ACTION_BLUETOOTH_SETTINGS, withPackage = false) }
            if (!hasPhoneState) {
                LinkRow(
                    title = stringResource(R.string.settings_signal),
                    subtitle = stringResource(R.string.settings_signal_desc),
                ) { permissionLauncher.launch(Permissions.PHONE_STATE) }
            }

            HorizontalDivider()
            Spacer(Modifier.height(12.dp))
            Text(stringResource(R.string.settings_special_access), style = MaterialTheme.typography.titleSmall)
            LinkRow(
                title = stringResource(R.string.settings_dnd),
                subtitle = stringResource(if (hasPolicy) R.string.settings_dnd_granted else R.string.settings_dnd_needed),
            ) { open(Settings.ACTION_NOTIFICATION_POLICY_ACCESS_SETTINGS, withPackage = false) }
            LinkRow(
                title = stringResource(R.string.settings_fullscreen),
                subtitle = stringResource(if (hasFullScreen) R.string.settings_fullscreen_granted else R.string.settings_fullscreen_needed),
            ) { open(Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT) }
            LinkRow(
                title = stringResource(R.string.settings_all_files),
                subtitle = stringResource(if (hasAllFiles) R.string.settings_all_files_granted else R.string.settings_all_files_optional),
            ) { open(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION) }
            LinkRow(
                title = stringResource(R.string.settings_notif_access),
                subtitle = stringResource(if (hasListener) R.string.common_granted else R.string.settings_notif_access_needed),
            ) { open(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS, withPackage = false) }

            HorizontalDivider()
            Spacer(Modifier.height(12.dp))
            Text(stringResource(R.string.settings_service_title), style = MaterialTheme.typography.titleSmall)
            Spacer(Modifier.height(4.dp))
            Text(
                if (running) stringResource(R.string.settings_service_running, Protocol.PORT.toString()) else stringResource(R.string.settings_service_stopped),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(8.dp))
            OutlinedButton(onClick = { if (running) TetherService.stop(context) else TetherService.start(context) }) {
                Text(stringResource(if (running) R.string.settings_service_stop else R.string.settings_service_start))
            }
            Spacer(Modifier.height(20.dp))
            HorizontalDivider()
            Spacer(Modifier.height(12.dp))
            Text(stringResource(R.string.settings_device_id_title), style = MaterialTheme.typography.titleSmall)
            Spacer(Modifier.height(4.dp))
            SelectionContainer {
                Text(
                    identity?.deviceId ?: stringResource(R.string.settings_device_id_generating),
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                )
            }
            Spacer(Modifier.height(4.dp))
            Text(
                stringResource(R.string.settings_device_id_hint),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(20.dp))
            Text(
                stringResource(R.string.settings_about, BuildConfig.VERSION_NAME),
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
private fun LinkRow(title: String, subtitle: String, external: Boolean = true, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (external) Icon(Icons.AutoMirrored.Filled.OpenInNew, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
