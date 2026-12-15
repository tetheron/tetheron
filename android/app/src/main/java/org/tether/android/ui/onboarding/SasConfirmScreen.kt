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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.tether.android.AppGraph
import org.tether.android.R
import org.tether.android.pairing.PairingState
import org.tether.android.ui.PairingFlowController
import org.tether.android.ui.message

@Composable
fun SasConfirmScreen(flows: PairingFlowController, onDone: () -> Unit, onCancel: () -> Unit) {
    val state by AppGraph.pairing.state.collectAsStateWithLifecycle()
    val flowStatus by flows.status.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()

    Scaffold { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            when (val s = state) {
                is PairingState.ShowSas -> SasBody(
                    s,
                    onConfirm = { scope.launch { AppGraph.pairing.confirm() } },
                    onReject = {
                        scope.launch { AppGraph.pairing.reject() }
                        onCancel()
                    },
                )

                is PairingState.AwaitingResponse -> {
                    CircularProgressIndicator()
                    Spacer(Modifier.height(16.dp))
                    Text(stringResource(R.string.pairing_waiting_peer, s.peer.name), style = MaterialTheme.typography.titleMedium)
                    Spacer(Modifier.height(24.dp))
                    TextButton(onClick = { scope.launch { AppGraph.pairing.reject() }; onCancel() }) { Text(stringResource(R.string.common_cancel)) }
                }

                is PairingState.AwaitingReveal -> {
                    // The PC asked; its code does not exist yet (ADR-0020). Nothing to compare or confirm.
                    CircularProgressIndicator()
                    Spacer(Modifier.height(16.dp))
                    Text(
                        stringResource(R.string.pairing_waiting_reveal, s.peer.name),
                        style = MaterialTheme.typography.titleMedium,
                        textAlign = TextAlign.Center,
                    )
                    Spacer(Modifier.height(24.dp))
                    TextButton(onClick = { scope.launch { AppGraph.pairing.reject() }; onCancel() }) {
                        Text(stringResource(R.string.pairing_cancel))
                    }
                }

                is PairingState.Completed -> {
                    Icon(Icons.Filled.CheckCircle, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(64.dp))
                    Spacer(Modifier.height(16.dp))
                    Text(stringResource(R.string.pairing_done_title, s.desktop.name), style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center)
                    Spacer(Modifier.height(8.dp))
                    Text(
                        stringResource(R.string.pairing_done_text),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )
                    Spacer(Modifier.height(24.dp))
                    Button(onClick = onDone, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.common_continue)) }
                }

                is PairingState.Failed -> {
                    Icon(Icons.Filled.ErrorOutline, contentDescription = null, tint = MaterialTheme.colorScheme.error, modifier = Modifier.size(64.dp))
                    Spacer(Modifier.height(16.dp))
                    Text(stringResource(R.string.pairing_failed_title), style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center)
                    Spacer(Modifier.height(8.dp))
                    Text(s.message(LocalContext.current), style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
                    Spacer(Modifier.height(24.dp))
                    Button(onClick = onCancel, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.common_back)) }
                }

                PairingState.Idle -> when (val f = flowStatus) {
                    is PairingFlowController.Status.Busy -> {
                        CircularProgressIndicator()
                        Spacer(Modifier.height(16.dp))
                        Text(f.message, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
                        Spacer(Modifier.height(24.dp))
                        TextButton(onClick = onCancel) { Text(stringResource(R.string.common_cancel)) }
                    }

                    is PairingFlowController.Status.Error -> {
                        Icon(Icons.Filled.ErrorOutline, contentDescription = null, tint = MaterialTheme.colorScheme.error, modifier = Modifier.size(64.dp))
                        Spacer(Modifier.height(16.dp))
                        Text(f.message, style = MaterialTheme.typography.bodyLarge, textAlign = TextAlign.Center)
                        Spacer(Modifier.height(24.dp))
                        Button(onClick = onCancel, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.common_back)) }
                    }

                    is PairingFlowController.Status.Connected -> {
                        LaunchedEffect(Unit) { onDone() }
                    }

                    PairingFlowController.Status.Idle -> {
                        Text(stringResource(R.string.pairing_none), style = MaterialTheme.typography.bodyLarge)
                        Spacer(Modifier.height(24.dp))
                        Button(onClick = onCancel) { Text(stringResource(R.string.common_back)) }
                    }
                }
            }
        }
    }
}

@Composable
private fun SasBody(s: PairingState.ShowSas, onConfirm: () -> Unit, onReject: () -> Unit) {
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(s.deadlineMs) {
        while (true) {
            now = System.currentTimeMillis()
            delay(250)
        }
    }
    val remaining = ((s.deadlineMs - now) / 1000).coerceAtLeast(0)
    val fraction = ((s.deadlineMs - now).toFloat() / 60_000f).coerceIn(0f, 1f)

    Text(
        stringResource(if (s.inbound) R.string.pairing_title_inbound else R.string.pairing_title_outbound, s.peer.name),
        style = MaterialTheme.typography.headlineSmall,
        textAlign = TextAlign.Center,
    )
    Spacer(Modifier.height(8.dp))
    Text(
        stringResource(R.string.pairing_compare),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
    )
    Spacer(Modifier.height(28.dp))
    Text(
        text = s.sas.chunked(3).joinToString(" "),
        fontSize = 48.sp,
        fontWeight = FontWeight.Bold,
        fontFamily = FontFamily.Monospace,
        letterSpacing = 4.sp,
        color = MaterialTheme.colorScheme.primary,
    )
    Spacer(Modifier.height(8.dp))
    Text(
        stringResource(R.string.pairing_pc_id, "${s.peer.deviceId.take(8)}…${s.peer.deviceId.takeLast(4)}"),
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    Spacer(Modifier.height(28.dp))
    LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth())
    Spacer(Modifier.height(4.dp))
    Text(stringResource(R.string.pairing_seconds_left, remaining), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    Spacer(Modifier.height(24.dp))
    if (s.weConfirmed) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            Spacer(Modifier.width(12.dp))
            Text(stringResource(if (s.peerConfirmed) R.string.pairing_finishing else R.string.pairing_waiting_confirm))
        }
    } else {
        if (s.peerConfirmed) {
            Text(stringResource(R.string.pairing_peer_confirmed), color = MaterialTheme.colorScheme.primary)
            Spacer(Modifier.height(8.dp))
        }
        Button(onClick = onConfirm, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.pairing_codes_match)) }
        Spacer(Modifier.height(8.dp))
        OutlinedButton(onClick = onReject, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.pairing_reject)) }
    }
}
