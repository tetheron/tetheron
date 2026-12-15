// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.misc

import android.content.ClipboardManager
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.launch
import org.tether.android.AppGraph
import org.tether.android.R
import org.tether.android.core.TLog
import org.tether.android.transport.Session
import org.tether.android.ui.components.DesktopPickerDialog
import org.tether.android.ui.theme.TetherTheme

/**
 * Translucent activity that reads the clipboard once it has window focus (the only
 * moment Android 10+ allows it), sends it to the paired desktop(s) and finishes.
 * Launched from the Quick Settings tile and the service notification action.
 */
class ClipboardSendActivity : ComponentActivity() {
    private var handled = false
    private var pendingText by mutableStateOf<String?>(null)
    private var choices by mutableStateOf<List<Session>>(emptyList())

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent {
            TetherTheme {
                val text = pendingText
                if (text != null && choices.size > 1) {
                    DesktopPickerDialog(
                        title = stringResource(R.string.clipboard_pick_title),
                        sessions = choices,
                        onPick = { s -> send(text, s) },
                        onDismiss = { finish() },
                    )
                }
            }
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || handled) return
        handled = true
        val cm = getSystemService(ClipboardManager::class.java)
        val text = cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(this)?.toString()
        if (intent.getBooleanExtra(EXTRA_AUTO, false)) {
            // Background sync: silent, all desktops, gone before the user notices.
            if (!text.isNullOrEmpty() && cm.primaryClipDescription?.label?.toString() != ClipboardFeature.LABEL) {
                AppGraph.scope.launch { AppGraph.clipboard.autoSend(text) }
            }
            finish()
            @Suppress("DEPRECATION")
            overridePendingTransition(0, 0)
            return
        }
        if (text.isNullOrEmpty()) {
            toast(getString(R.string.clipboard_empty))
            finish()
            return
        }
        val targets = AppGraph.clipboard.targets()
        when (targets.size) {
            0 -> {
                toast(getString(R.string.share_no_pc))
                finish()
            }
            1 -> send(text, targets[0])
            else -> {
                pendingText = text
                choices = targets
            }
        }
    }

    private fun send(text: String, target: Session) {
        lifecycleScope.launch {
            val n = AppGraph.clipboard.sendClipboard(text, target)
            TLog.i("Clipboard", "sent clipboard to ${target.peer?.name}: $n")
            toast(
                if (n > 0) getString(R.string.clipboard_sent, target.peer?.name ?: getString(R.string.common_pc_fallback))
                else getString(R.string.clipboard_nothing_sent),
            )
            finish()
        }
    }

    private fun toast(msg: String) = Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()

    companion object {
        /** Started by the background clipboard watcher: no UI, send to every desktop. */
        const val EXTRA_AUTO = "org.tether.android.extra.CLIPBOARD_AUTO"
    }
}
