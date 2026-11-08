// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui.settings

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
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import org.tether.android.AppGraph
import org.tether.android.BuildConfig
import org.tether.android.service.TetherService

@Composable
fun SettingsScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val settings by AppGraph.settings.state.collectAsStateWithLifecycle()
    val identity by AppGraph.identityFlow.collectAsStateWithLifecycle()
    val running by AppGraph.engine.running.collectAsStateWithLifecycle()
    var name by remember { mutableStateOf("") }
    LaunchedEffect(settings?.deviceName) { settings?.deviceName?.let { if (name.isEmpty()) name = it } }

    fun saveName() {
        val trimmed = name.trim()
        if (trimmed.isNotEmpty() && trimmed != settings?.deviceName) {
            scope.launch {
                AppGraph.settings.setDeviceName(trimmed)
                AppGraph.nsd.restart()
            }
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
private fun SwitchRow(title: String, subtitle: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Switch(checked = checked, onCheckedChange = onChange)
    }
}
