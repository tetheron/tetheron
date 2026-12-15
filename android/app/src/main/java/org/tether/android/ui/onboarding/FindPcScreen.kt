// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui.onboarding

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
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.tether.android.AppGraph
import org.tether.android.R
import org.tether.android.discovery.DiscoveredDesktop
import org.tether.android.discovery.DiscoverySource
import org.tether.android.service.TetherService
import org.tether.android.transport.Protocol
import org.tether.android.ui.PairingFlowController
import org.tether.android.ui.components.StatusBanner

@Composable
fun FindPcScreen(
    flows: PairingFlowController,
    onboarding: Boolean,
    onScanQr: () -> Unit,
    onConnectedToPaired: () -> Unit,
    onBack: (() -> Unit)?,
) {
    val context = LocalContext.current
    val desktops by AppGraph.discovery.desktops.collectAsStateWithLifecycle()
    val trusted by AppGraph.trust.desktops.collectAsStateWithLifecycle()
    val status by flows.status.collectAsStateWithLifecycle()
    val listening by AppGraph.engine.listening.collectAsStateWithLifecycle()
    var manualDialog by remember { mutableStateOf(false) }

    // Discovery and the listening socket need the service.
    LaunchedEffect(Unit) {
        TetherService.start(context)
        flows.clear()
    }
    LaunchedEffect(status) {
        if (status is PairingFlowController.Status.Connected) {
            flows.clear()
            onConnectedToPaired()
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(if (onboarding) R.string.find_pc_title_onboarding else R.string.find_pc_title_add)) },
                navigationIcon = {
                    if (onBack != null) IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.common_back)) }
                },
            )
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(horizontal = 16.dp),
        ) {
            Text(
                stringResource(R.string.find_pc_intro),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(12.dp))
            // The QR code is the recommended way: its secret reaches the phone through the
            // camera and nothing has to be compared by eye (ADR-0020).
            Button(onClick = onScanQr, modifier = Modifier.fillMaxWidth()) {
                Icon(Icons.Filled.QrCodeScanner, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.find_pc_scan_qr))
            }
            Spacer(Modifier.height(4.dp))
            Text(
                stringResource(R.string.find_pc_scan_qr_hint),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(12.dp))
            when (val s = status) {
                is PairingFlowController.Status.Busy -> {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                        Spacer(Modifier.width(12.dp))
                        Text(s.message, style = MaterialTheme.typography.bodyMedium)
                    }
                    Spacer(Modifier.height(12.dp))
                }
                is PairingFlowController.Status.Error -> {
                    StatusBanner(text = s.message, actionLabel = stringResource(R.string.find_pc_dismiss), onAction = { flows.clear() })
                    Spacer(Modifier.height(12.dp))
                }
                else -> Unit
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.find_pc_code_title), style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                if (!listening) Text(stringResource(R.string.find_pc_starting), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                TextButton(onClick = { manualDialog = true }) {
                    Icon(Icons.Filled.Keyboard, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text(stringResource(R.string.find_pc_enter_address))
                }
            }
            Text(
                stringResource(R.string.find_pc_code_hint),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(8.dp))
            if (desktops.isEmpty()) {
                LinearProgressIndicator(Modifier.fillMaxWidth())
                Spacer(Modifier.height(12.dp))
                Text(
                    stringResource(R.string.find_pc_searching),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    items(desktops, key = { it.key }) { d ->
                        val isTrusted = d.id.isNotEmpty() && trusted.any { it.id == d.id }
                        DesktopRow(
                            desktop = d,
                            trusted = isTrusted,
                            busy = status is PairingFlowController.Status.Busy,
                            onAction = { flows.connectAndPair(d) },
                            onRemove = if (DiscoverySource.MANUAL in d.sources && d.id.isEmpty()) ({ AppGraph.discovery.removeManual(d.key) }) else null,
                        )
                    }
                }
            }
        }
    }

    if (manualDialog) {
        ManualAddressDialog(
            onDismiss = { manualDialog = false },
            onConnect = { text ->
                manualDialog = false
                flows.connectManual(text)
            },
        )
    }
}

@Composable
private fun DesktopRow(
    desktop: DiscoveredDesktop,
    trusted: Boolean,
    busy: Boolean,
    onAction: () -> Unit,
    onRemove: (() -> Unit)?,
) {
    Card(Modifier.fillMaxWidth()) {
        Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.Computer, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(desktop.name, style = MaterialTheme.typography.titleMedium)
                val addr = desktop.addresses.firstOrNull()?.let { "${it.address?.hostAddress ?: it.hostString}:${it.port}" } ?: ""
                val via = desktop.sources.joinToString("/") { it.name.lowercase() }
                Text("$addr · $via", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (onRemove != null) TextButton(onClick = onRemove) { Text(stringResource(R.string.find_pc_remove)) }
            Button(onClick = onAction, enabled = !busy) { Text(stringResource(if (trusted) R.string.common_connect else R.string.find_pc_pair)) }
        }
    }
}

@Composable
fun ManualAddressDialog(onDismiss: () -> Unit, onConnect: (String) -> Unit) {
    var text by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.find_pc_manual_title)) },
        text = {
            Column {
                Text(stringResource(R.string.find_pc_manual_text, Protocol.PORT.toString()))
                Spacer(Modifier.height(12.dp))
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it },
                    singleLine = true,
                    label = { Text(stringResource(R.string.find_pc_manual_label)) },
                    placeholder = { Text(stringResource(R.string.find_pc_manual_example)) },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = { TextButton(onClick = { onConnect(text) }, enabled = text.isNotBlank()) { Text(stringResource(R.string.common_connect)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}
