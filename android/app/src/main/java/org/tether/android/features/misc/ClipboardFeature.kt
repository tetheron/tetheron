// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.misc

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.SystemClock
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Protocol
import org.tether.android.transport.Session
import org.tether.proto.v1.Clipboard
import org.tether.proto.v1.Envelope
import org.tether.proto.v1.ShareText
import java.io.IOException

/**
 * Clipboard and share (docs/reference/protocol.md "Clipboard and share"), kept in sync both ways.
 *
 * Receiving `Clipboard` sets the primary clip. Sending is automatic: while the app is in
 * the foreground the clip-changed listener reads and sends directly. In the background
 * Android 10+ refuses clipboard access to non-focused apps, so (like KDE Connect) we
 * watch logcat for ClipboardService's "Denied clipboard access to <us>" line, which the
 * system logs when it skips notifying our listener, and flash an invisible activity that
 * gains focus, reads the clip and sends it. That needs two one-time adb grants:
 * `pm grant org.tether.android android.permission.READ_LOGS` and
 * `appops set org.tether.android SYSTEM_ALERT_WINDOW allow` (background activity start).
 * Without them the Quick Settings tile, share sheet and notification action still work.
 * A clip we received is never echoed back.
 */
class ClipboardFeature(private val context: Context, private val settings: SettingsRepository) : Feature {
    private var engine: EngineContext? = null
    private val clipboard = context.getSystemService(ClipboardManager::class.java)

    /** Text of the clip we last set, cleared as soon as the primary clip changes to something else. */
    @Volatile private var lastReceived: String? = null
    /** Last text we sent automatically, so repeated notifications do not resend it. */
    @Volatile private var lastSent: String? = null
    @Volatile private var lastFlashAt = 0L
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val clipListener = ClipboardManager.OnPrimaryClipChangedListener {
        // Fires for our own setPrimaryClip too; keep the guard only while the clip is still ours.
        val current = runCatching { clipboard.primaryClipDescription?.label?.toString() }.getOrNull()
        if (current == LABEL) return@OnPrimaryClipChangedListener
        lastReceived = null
        // Only delivered while we may read the clipboard (foreground): send it right away.
        val text = runCatching { clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString() }.getOrNull()
        if (!text.isNullOrEmpty()) scope.launch { autoSend(text) }
    }

    init {
        runCatching { clipboard.addPrimaryClipChangedListener(clipListener) }
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
        scope.launch { watchDenials() }
    }

    /** True when the adb grants for background sync are present. */
    fun backgroundSyncAvailable(): Boolean =
        context.checkSelfPermission(android.Manifest.permission.READ_LOGS) == PackageManager.PERMISSION_GRANTED &&
            android.provider.Settings.canDrawOverlays(context)

    /** Sends [text] to every connected desktop unless it is an echo or a repeat. Used by the automatic paths. */
    suspend fun autoSend(text: String): Int {
        if (settings.state.value?.clipboardEnabled == false) return 0
        if (text == lastSent || text == lastReceived) return 0
        val n = sendClipboard(text)
        if (n > 0) {
            lastSent = text
            TLog.i(TAG, "clipboard synced to $n desktop(s) (${text.length} chars)")
        }
        return n
    }

    private suspend fun watchDenials() {
        if (context.checkSelfPermission(android.Manifest.permission.READ_LOGS) != PackageManager.PERMISSION_GRANTED) {
            TLog.i(TAG, "READ_LOGS not granted; background clipboard sync off (adb shell pm grant ${context.packageName} android.permission.READ_LOGS)")
            return
        }
        // AOSP logs "Denied clipboard access to <pkg>", Android 14+/One UI "Denying clipboard access to <pkg>,".
        val needle = "clipboard access to ${context.packageName}"
        while (scope.isActive) {
            var process: Process? = null
            try {
                // -T 1: start at the newest line (skipped below) and follow.
                process = ProcessBuilder("logcat", "-T", "1", "-v", "brief", "ClipboardService:E", "*:S").redirectErrorStream(true).start()
                TLog.i(TAG, "watching ClipboardService for background clipboard changes")
                var first = true
                process.inputStream.bufferedReader().useLines { lines ->
                    for (line in lines) {
                        if (first) { first = false; continue }
                        if (line.contains(needle)) onDenied()
                    }
                }
            } catch (e: Exception) {
                TLog.w(TAG, "clipboard log watcher failed: ${e.message}")
            } finally {
                process?.destroy()
            }
            delay(5_000)
        }
    }

    private fun onDenied() {
        if (settings.state.value?.clipboardEnabled == false || targets().isEmpty()) return
        val now = SystemClock.elapsedRealtime()
        if (now - lastFlashAt < 500) return
        lastFlashAt = now
        TLog.d(TAG, "clipboard changed in background; reading it")
        if (!android.provider.Settings.canDrawOverlays(context)) {
            TLog.d(TAG, "clipboard changed in background but SYSTEM_ALERT_WINDOW is not allowed")
            return
        }
        try {
            context.startActivity(
                Intent(context, ClipboardSendActivity::class.java)
                    .putExtra(ClipboardSendActivity.EXTRA_AUTO, true)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION or Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS),
            )
        } catch (e: Exception) {
            TLog.w(TAG, "cannot start clipboard reader: ${e.message}")
        }
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        val clip = envelope.clipboard ?: return false
        if (!enabled(session)) return true
        val text = clip.text
        if (text.isEmpty() || text.toByteArray(Charsets.UTF_8).size > Protocol.CLIPBOARD_MAX_BYTES) return true
        lastReceived = text
        withContext(Dispatchers.Main) {
            try {
                clipboard.setPrimaryClip(ClipData.newPlainText(LABEL, text))
                TLog.i(TAG, "clipboard set from ${session.peer?.name} (${text.length} chars)")
            } catch (e: Exception) {
                TLog.w(TAG, "cannot set clipboard", e)
            }
        }
        return true
    }

    /** Paired desktops that accept clipboard frames. */
    fun targets(): List<Session> = engine?.pairedSessions().orEmpty().filter { enabled(it) }

    /**
     * Sends [text] as `Clipboard` to [target] (or every target). Returns the number of
     * desktops it went to; 0 when the text is what we last received (no echo) or nobody is connected.
     */
    suspend fun sendClipboard(text: String, target: Session? = null): Int {
        if (text.isEmpty()) return 0
        if (text == lastReceived) {
            TLog.d(TAG, "not echoing the clip we received")
            return 0
        }
        val payload = capBytes(text, Protocol.CLIPBOARD_MAX_BYTES)
        val sessions = target?.let { listOf(it) } ?: targets()
        var sent = 0
        for (s in sessions) {
            try {
                s.send { seq -> Envelope(seq = seq, clipboard = Clipboard(text = payload, ts_ms = System.currentTimeMillis())) }
                sent++
            } catch (e: IOException) {
                TLog.d(TAG, "clipboard to ${s.peer?.name} failed: ${e.message}")
            }
        }
        return sent
    }

    /** `ShareText` from the share sheet: a URL opens on the desktop, other text lands in its clipboard. */
    suspend fun shareText(text: String, target: Session? = null): Int {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return 0
        val url = extractUrl(trimmed)
        val frame = ShareText(text = if (url == null) trimmed else "", url = url.orEmpty(), open_ = url != null)
        val sessions = target?.let { listOf(it) } ?: targets()
        var sent = 0
        for (s in sessions) {
            try {
                s.send { seq -> Envelope(seq = seq, share_text = frame) }
                sent++
            } catch (e: IOException) {
                TLog.d(TAG, "ShareText to ${s.peer?.name} failed: ${e.message}")
            }
        }
        return sent
    }

    private fun enabled(session: Session) = session.peer?.has("clipboard") == true && settings.state.value?.clipboardEnabled != false

    companion object {
        private const val TAG = "Clipboard"
        const val LABEL = "Tether"
        private val URL = Regex("^(https?://|www\\.)\\S+$", RegexOption.IGNORE_CASE)

        /** Truncates on a character boundary so the UTF-8 form fits in [maxBytes]. */
        fun capBytes(text: String, maxBytes: Int): String {
            if (text.toByteArray(Charsets.UTF_8).size <= maxBytes) return text
            var end = minOf(text.length, maxBytes)
            while (end > 0 && text.substring(0, end).toByteArray(Charsets.UTF_8).size > maxBytes) end -= maxOf(1, end / 50)
            return text.substring(0, end)
        }

        /** The shared text when it is a single URL (what browsers share), else null. */
        fun extractUrl(text: String): String? {
            if (!URL.matches(text)) return null
            return if (text.startsWith("www.", ignoreCase = true)) "https://$text" else text
        }
    }
}
