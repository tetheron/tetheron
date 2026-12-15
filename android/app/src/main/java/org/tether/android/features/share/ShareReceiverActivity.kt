// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.share

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.core.content.IntentCompat
import android.provider.OpenableColumns
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.tether.android.AppGraph
import org.tether.android.R
import org.tether.android.core.TLog
import org.tether.android.features.files.DownloadSink
import java.io.File
import java.io.IOException
import java.util.UUID
import org.tether.android.transport.Session
import org.tether.android.ui.components.DesktopPickerDialog
import org.tether.android.ui.theme.TetherTheme

/**
 * Share-sheet target for `ACTION_SEND` / `ACTION_SEND_MULTIPLE`. Streams (`EXTRA_STREAM`)
 * become a file transfer; plain text becomes `ShareText` (URLs open on the desktop).
 * Asks which PC when several are connected.
 */
class ShareReceiverActivity : ComponentActivity() {
    private sealed interface Payload {
        data class Text(val text: String) : Payload
        data class Files(val uris: List<Uri>) : Payload
    }

    private var payload: Payload? = null
    private var choices by mutableStateOf<List<Session>>(emptyList())
    private var staging by mutableStateOf(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val p = extract(intent)
        if (p == null) {
            toast(getString(R.string.share_nothing))
            finish()
            return
        }
        payload = p
        val targets = when (p) {
            is Payload.Text -> AppGraph.clipboard.targets()
            is Payload.Files -> AppGraph.files.targets()
        }
        when (targets.size) {
            0 -> {
                toast(getString(R.string.share_no_pc))
                finish()
                return
            }
            1 -> Unit // delivered below, after the content is set so the staging spinner can show
            else -> choices = targets
        }
        setContent {
            TetherTheme {
                if (staging) {
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                } else if (choices.size > 1) {
                    DesktopPickerDialog(
                        title = if (p is Payload.Files) pluralStringResource(R.plurals.share_pick_files_title, p.uris.size, p.uris.size)
                        else stringResource(R.string.share_pick_text_title),
                        sessions = choices,
                        onPick = { s -> deliver(p, s) },
                        onDismiss = { finish() },
                    )
                }
            }
        }
        if (targets.size == 1) deliver(p, targets[0])
    }

    private fun extract(intent: Intent?): Payload? {
        intent ?: return null
        val uris: List<Uri> = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
            Intent.ACTION_SEND_MULTIPLE -> IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
            else -> emptyList()
        }
        if (uris.isNotEmpty()) return Payload.Files(uris)
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()?.trim()
        if (!text.isNullOrEmpty()) return Payload.Text(text)
        return null
    }

    private fun deliver(p: Payload, target: Session) {
        val peerId = target.peer?.deviceId ?: run { finish(); return }
        when (p) {
            is Payload.Text -> lifecycleScope.launch {
                val n = AppGraph.clipboard.shareText(p.text, target)
                toast(
                    if (n > 0) getString(R.string.share_sent, target.peer?.name ?: getString(R.string.common_pc_fallback))
                    else getString(R.string.share_failed),
                )
                finish()
            }
            is Payload.Files -> {
                // The ACTION_SEND read grant dies with this activity and granting to ourselves is a
                // no-op, so copy the content into the cache while we still hold it, then hand the
                // local files to the transfer (deleted when it ends).
                staging = true
                lifecycleScope.launch {
                    val staged = withContext(Dispatchers.IO) { stage(p.uris) }
                    if (staged.isEmpty()) {
                        toast(getString(R.string.share_unreadable))
                    } else {
                        AppGraph.files.sendFiles(peerId, staged, deleteAfter = true)
                        TLog.i("Share", "offering ${staged.size} file(s) to ${target.peer?.name}")
                        toast(
                            resources.getQuantityString(
                                R.plurals.share_sending, staged.size, staged.size,
                                target.peer?.name ?: getString(R.string.common_pc_fallback),
                            ),
                        )
                    }
                    finish()
                }
            }
        }
    }

    /** Copies each shared item to `cache/outgoing/<uuid>/<display name>`; returns file:// URIs. */
    private fun stage(uris: List<Uri>): List<Uri> {
        val dir = File(File(cacheDir, "outgoing"), UUID.randomUUID().toString()).apply { mkdirs() }
        val out = ArrayList<Uri>()
        for (uri in uris) {
            try {
                var name = uri.lastPathSegment?.substringAfterLast('/') ?: "file"
                contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                    if (c.moveToFirst() && !c.isNull(0)) c.getString(0)?.let { name = it }
                }
                var target = File(dir, DownloadSink.sanitise(name))
                var n = 2
                while (target.exists()) target = File(dir, DownloadSink.sanitise(name).let { base ->
                    val dot = base.lastIndexOf('.')
                    if (dot > 0) "${base.substring(0, dot)} ($n).${base.substring(dot + 1)}" else "$base ($n)"
                }).also { n++ }
                contentResolver.openInputStream(uri)?.use { input -> target.outputStream().use { input.copyTo(it) } }
                    ?: throw IOException("no stream for $uri")
                out += Uri.fromFile(target)
            } catch (e: Exception) {
                TLog.w("Share", "cannot stage $uri: ${e.message}")
            }
        }
        return out
    }

    private fun toast(msg: String) = Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
}
