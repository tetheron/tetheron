// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.misc

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.tether.android.AppGraph
import org.tether.android.R
import org.tether.android.ui.theme.TetherTheme

/** Full-screen "your PC is ringing this phone" screen with a Stop button. */
class RingActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setShowWhenLocked(true)
        setTurnScreenOn(true)
        if (intent?.action == ACTION_STOP) {
            AppGraph.ring.stop()
            finish()
            return
        }
        setContent {
            TetherTheme {
                val ringing by AppGraph.ring.ringing.collectAsStateWithLifecycle()
                LaunchedEffect(ringing) { if (!ringing) finish() }
                Column(
                    Modifier.fillMaxSize().background(MaterialTheme.colorScheme.errorContainer).padding(32.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Icon(Icons.Filled.NotificationsActive, contentDescription = null, modifier = Modifier.size(96.dp), tint = MaterialTheme.colorScheme.onErrorContainer)
                    Spacer(Modifier.height(24.dp))
                    Text(stringResource(R.string.ring_title), style = MaterialTheme.typography.headlineMedium, color = MaterialTheme.colorScheme.onErrorContainer)
                    Spacer(Modifier.height(8.dp))
                    Text(stringResource(R.string.ring_auto_stop), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onErrorContainer)
                    Spacer(Modifier.height(48.dp))
                    Button(onClick = { AppGraph.ring.stop(); finish() }, modifier = Modifier.fillMaxWidth().height(64.dp)) {
                        Text(stringResource(R.string.action_stop), style = MaterialTheme.typography.titleLarge)
                    }
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (intent.action == ACTION_STOP) {
            AppGraph.ring.stop()
            finish()
        }
    }

    companion object {
        const val ACTION_STOP = "org.tether.android.action.RING_STOP"
    }
}
