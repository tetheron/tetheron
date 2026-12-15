// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui.home

import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import android.text.format.DateUtils
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.UploadFile
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import org.tether.android.AppGraph
import org.tether.android.R
import org.tether.android.core.TrustedDesktop
import org.tether.android.service.TetherService
import org.tether.android.transport.Hold
import org.tether.android.transport.HoldSource
import org.tether.android.transport.Session
import org.tether.android.transport.SessionState
import org.tether.android.ui.PlatformChecks
import org.tether.android.ui.components.StatusBanner
import org.tether.android.ui.rememberResumeTick

@Composable
fun HomeScreen(onAddPc: () -> Unit, onSettings: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val trusted by AppGraph.trust.desktops.collectAsStateWithLifecycle()
    val sessions by AppGraph.engine.sessions.collectAsStateWithLifecycle()
    val dialing by AppGraph.engine.dialing.collectAsStateWithLifecycle()
    val holds by AppGraph.engine.holds.collectAsStateWithLifecycle()
    val running by AppGraph.engine.running.collectAsStateWithLifecycle()
    val battery by AppGraph.battery.battery.collectAsStateWithLifecycle()
    val settings by AppGraph.settings.state.collectAsStateWithLifecycle()
    val listenerConnected by AppGraph.notifications.listenerConnected.collectAsStateWithLifecycle()
    val btStatus by AppGraph.bluetooth.status.collectAsStateWithLifecycle()
    val tick = rememberResumeTick()
    val listenerEnabled = remember(tick, listenerConnected) { PlatformChecks.notificationListenerEnabled(context) }
    var unpairTarget by remember { mutableStateOf<TrustedDesktop?>(null) }
    // "Send files": SAF picker → file transfer to the chosen PC (share sheet is the other entry point).
    var pickTarget by remember { mutableStateOf<String?>(null) }
    val filePicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris: List<Uri> ->
        val target = pickTarget
        pickTarget = null
        if (uris.isNotEmpty() && target != null) {
            uris.forEach { runCatching { context.contentResolver.takePersistableUriPermission(it, Intent.FLAG_GRANT_READ_URI_PERMISSION) } }
            AppGraph.files.sendFiles(target, uris)
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.app_name)) },
                actions = { IconButton(onClick = onSettings) { Icon(Icons.Filled.Settings, contentDescription = stringResource(R.string.settings_title)) } },
            )
        },
        floatingActionButton = {
            ExtendedFloatingActionButton(
                onClick = onAddPc,
                icon = { Icon(Icons.Filled.Add, contentDescription = null) },
                text = { Text(stringResource(R.string.home_add_pc)) },
            )
        },
    ) { padding ->
        LazyColumn(
            modifier = Modifier.fillMaxSize().padding(padding),
            contentPadding = androidx.compose.foundation.layout.PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 96.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (!listenerEnabled) {
                item {
                    StatusBanner(
                        text = stringResource(R.string.home_banner_listener_off),
                        actionLabel = stringResource(R.string.home_banner_fix),
                        onAction = {
                            runCatching { context.startActivity(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)) }
                        },
                    )
                }
            }
            if (!running && trusted.isNotEmpty()) {
                item {
                    StatusBanner(
                        text = stringResource(R.string.home_banner_service_stopped),
                        actionLabel = stringResource(R.string.home_banner_start),
                        onAction = { TetherService.start(context) },
                        isError = false,
                    )
                }
            }
            item { Text(stringResource(R.string.home_paired_pcs), style = MaterialTheme.typography.titleMedium) }
            if (trusted.isEmpty()) {
                item {
                    Card(Modifier.fillMaxWidth()) {
                        Text(
                            stringResource(R.string.home_no_pc),
                            modifier = Modifier.padding(16.dp),
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                }
            }
            items(trusted, key = { it.id }) { d ->
                DesktopCard(
                    desktop = d,
                    session = sessions[d.id],
                    dialing = d.id in dialing,
                    hold = holds[d.id],
                    batteryText = battery?.let { stringResource(if (it.charging) R.string.home_battery_sent_charging else R.string.home_battery_sent, it.level) },
                    bluetoothText = btStatus[d.id]?.let { bluetoothLine(it) },
                    onConnect = { AppGraph.engine.reconnect(d.id); TetherService.start(context) },
                    onDisconnect = { AppGraph.engine.disconnect(d.id) },
                    onUnpair = { unpairTarget = d },
                    onSendFiles = {
                        pickTarget = d.id
                        runCatching { filePicker.launch(arrayOf("*/*")) }
                    },
                )
            }
            item {
                Spacer(Modifier.height(8.dp))
                Text(stringResource(R.string.home_notifications), style = MaterialTheme.typography.titleMedium)
            }
            item {
                Card(Modifier.fillMaxWidth()) {
                    Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text(stringResource(R.string.home_sync_notifications), style = MaterialTheme.typography.bodyLarge)
                            Text(stringResource(R.string.home_sync_notifications_desc), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        Switch(
                            checked = settings?.syncNotifications ?: true,
                            onCheckedChange = { v -> scope.launch { AppGraph.settings.setSyncNotifications(v) } },
                        )
                    }
                }
            }
            item { Text(stringResource(R.string.home_apps), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            appListItems(settings?.blockedPackages ?: emptySet(), settings?.recentPackages ?: emptySet()) { pkg, enabled ->
                scope.launch { AppGraph.settings.setPackageEnabled(pkg, enabled) }
            }
        }
    }

    unpairTarget?.let { d ->
        AlertDialog(
            onDismissRequest = { unpairTarget = null },
            title = { Text(stringResource(R.string.home_unpair_title, d.name)) },
            text = { Text(stringResource(R.string.home_unpair_text)) },
            confirmButton = {
                TextButton(onClick = {
                    unpairTarget = null
                    scope.launch { AppGraph.engine.unpair(d.id) }
                }) { Text(stringResource(R.string.home_unpair)) }
            },
            dismissButton = { TextButton(onClick = { unpairTarget = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }
}

@Composable
private fun DesktopCard(
    desktop: TrustedDesktop,
    session: Session?,
    dialing: Boolean,
    hold: Hold?,
    batteryText: String?,
    bluetoothText: String?,
    onConnect: () -> Unit,
    onDisconnect: () -> Unit,
    onUnpair: () -> Unit,
    onSendFiles: () -> Unit,
) {
    val state = session?.state?.collectAsStateWithLifecycle()?.value
    val connected = state is SessionState.Paired
    val lostTrust = state is SessionState.Unpaired
    val held = hold != null && !connected
    // ADR-0012: a held desktop shows why instead of a reconnecting spinner.
    val statusText = when {
        connected -> stringResource(R.string.home_status_connected)
        lostTrust -> stringResource(R.string.home_status_lost_trust)
        hold != null && hold.source == HoldSource.LOCAL -> stringResource(R.string.home_status_held_local)
        hold != null && hold.reason == "shutdown" -> stringResource(R.string.home_status_held_shutdown)
        hold != null -> stringResource(R.string.home_status_held_remote)
        dialing -> stringResource(R.string.home_status_connecting)
        else -> stringResource(R.string.home_status_not_connected)
    }
    val statusColor = when {
        connected -> MaterialTheme.colorScheme.primary
        lostTrust -> MaterialTheme.colorScheme.error
        dialing && !held -> MaterialTheme.colorScheme.tertiary
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    val canSendFiles = connected && (state as? SessionState.Paired)?.peer?.has("files") == true
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Filled.Computer, contentDescription = null, tint = statusColor, modifier = Modifier.size(32.dp))
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f)) {
                    Text(desktop.name, style = MaterialTheme.typography.titleMedium)
                    Text(statusText, style = MaterialTheme.typography.bodyMedium, color = statusColor)
                }
            }
            Spacer(Modifier.height(8.dp))
            val seenText = when {
                connected -> stringResource(R.string.home_online_now)
                desktop.lastSeen > 0 ->
                    stringResource(R.string.home_last_seen, DateUtils.getRelativeTimeSpanString(desktop.lastSeen).toString())
                else -> stringResource(R.string.home_last_seen_never)
            }
            val addressText = desktop.lastAddresses.firstOrNull()?.let { stringResource(R.string.home_address, it) }
            val details = buildList {
                if (connected && batteryText != null) add(batteryText)
                if (connected && bluetoothText != null) add(bluetoothText)
                add(seenText)
                addressText?.let { add(it) }
            }
            details.forEach { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            Spacer(Modifier.height(8.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                if (connected) OutlinedButton(onClick = onDisconnect) { Text(stringResource(R.string.home_disconnect)) }
                else OutlinedButton(onClick = onConnect, enabled = !dialing || held) { Text(stringResource(R.string.common_connect)) }
                if (canSendFiles) {
                    IconButton(onClick = onSendFiles) { Icon(Icons.Filled.UploadFile, contentDescription = stringResource(R.string.home_send_files)) }
                }
                Spacer(Modifier.weight(1f))
                TextButton(onClick = onUnpair) { Text(stringResource(R.string.home_unpair), color = MaterialTheme.colorScheme.error) }
            }
        }
    }
}

/** One line for the PC card: Bluetooth bond / call-audio state as reported to that PC (ADR-0015). */
@Composable
private fun bluetoothLine(s: org.tether.android.features.bluetooth.BluetoothFeature.Status): String = when {
    !s.permission -> stringResource(R.string.home_bt_permission_missing)
    !s.adapterOn -> stringResource(R.string.home_bt_off)
    s.hfpConnected -> stringResource(R.string.home_bt_connected)
    s.bonded -> stringResource(R.string.home_bt_bonded)
    s.pcName.isNotBlank() -> stringResource(R.string.home_bt_not_paired_with, s.pcName)
    else -> stringResource(R.string.home_bt_not_paired)
}
