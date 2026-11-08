// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.tether.android.pairing.QrPairing
import org.tether.android.ui.theme.TetherTheme

class MainActivity : ComponentActivity() {
    /** QR payload delivered through the `tether://pair` deep link, consumed once by the UI. */
    private var pendingQr by mutableStateOf<QrPairing?>(null)
    private var showPairing by mutableStateOf(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        consume(intent)
        setContent {
            TetherTheme {
                TetherNavHost(
                    pendingQr = pendingQr,
                    onQrConsumed = { pendingQr = null },
                    showPairing = showPairing,
                    onPairingShown = { showPairing = false },
                )
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        consume(intent)
    }

    private fun consume(intent: Intent?) {
        if (intent == null) return
        if (intent.action == Intent.ACTION_VIEW) {
            intent.dataString?.let { QrPairing.parse(it) }?.let { pendingQr = it }
        }
        if (intent.action == ACTION_SHOW_PAIRING) showPairing = true
    }

    companion object {
        const val ACTION_SHOW_PAIRING = "org.tether.android.action.SHOW_PAIRING"
    }
}
