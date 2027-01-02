// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.update

import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import androidx.core.app.NotificationCompat
import androidx.core.net.toUri
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.tether.android.R
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.core.UpdateState
import org.tether.android.service.NotificationChannels
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/** What one check found. */
sealed interface UpdateOutcome {
    data object UpToDate : UpdateOutcome
    data class Available(val version: String, val url: String) : UpdateOutcome
    data object Failed : UpdateOutcome
}

/**
 * Asks GitHub for the latest release and tells the user about a newer one (ADR-0023, phase 1).
 * Nothing is downloaded. The request carries the app's version and the stored ETag, nothing
 * about the user or the phone. With the setting off no request is made.
 */
class UpdateChecker(
    private val context: Context,
    private val settings: SettingsRepository,
    private val appVersion: String,
) {
    private val mutex = Mutex()

    /** The stored release when it is newer than this app and the check is switched on. */
    fun available(checkEnabled: Boolean, state: UpdateState?): UpdateOutcome.Available? {
        val latest = state?.latestVersion ?: return null
        if (!checkEnabled || !UpdateLogic.isNewer(latest, appVersion)) return null
        return UpdateOutcome.Available(latest, UpdateLogic.releaseUrl(state.releaseUrl))
    }

    /**
     * The schedule, for the foreground service: nothing at start, a first look after ten
     * minutes, then one every hour. A request is made only when one is due and the phone is online.
     */
    suspend fun runSchedule() {
        delay(FIRST_DELAY_MS)
        while (true) {
            try {
                checkIfDue()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                TLog.w(TAG, "update check failed", e)
            }
            delay(TICK_MS)
        }
    }

    private suspend fun checkIfDue() {
        if (!settings.current().updateCheck) return
        val state = settings.currentUpdateState()
        if (!UpdateLogic.isCheckDue(System.currentTimeMillis(), state.lastSuccess, state.lastFailure)) return
        if (!online()) return
        val outcome = check() ?: return
        if (outcome is UpdateOutcome.Available) notifyOnce(outcome)
    }

    /**
     * "Check now" in the settings. The user sees the answer there, so a newer version found
     * this way is not announced again by a notification. Null when the check is switched off.
     */
    suspend fun checkNow(): UpdateOutcome? {
        val outcome = check()
        if (outcome is UpdateOutcome.Available) settings.setUpdateNotifiedVersion(outcome.version)
        return outcome
    }

    /** One request. Null, and no request, when the check is switched off. */
    private suspend fun check(): UpdateOutcome? = mutex.withLock { checkLocked() }

    private suspend fun checkLocked(): UpdateOutcome? {
        if (!settings.current().updateCheck) return null
        val state = settings.currentUpdateState()
        // The ETag is only of use with the release it belongs to.
        val etag = state.etag.takeIf { state.latestVersion != null }
        val ok = try {
            withContext(Dispatchers.IO) { request(etag) }
        } catch (e: IOException) {
            TLog.d(TAG, "request failed: $e")
            false
        } catch (e: SecurityException) {
            TLog.w(TAG, "request not allowed", e)
            false
        }
        if (!ok) {
            settings.setUpdateFailed(System.currentTimeMillis())
            return UpdateOutcome.Failed
        }
        return available(true, settings.currentUpdateState()) ?: UpdateOutcome.UpToDate
    }

    /** True when GitHub named a release (200) or confirmed the stored one (304); stores the result. */
    private suspend fun request(etag: String?): Boolean {
        val conn = URL(UpdateLogic.LATEST_URL).openConnection() as HttpURLConnection
        try {
            conn.requestMethod = "GET"
            conn.connectTimeout = TIMEOUT_MS
            conn.readTimeout = TIMEOUT_MS
            // No redirect is followed, so the request never goes to another host.
            conn.instanceFollowRedirects = false
            conn.useCaches = false
            conn.setRequestProperty("Accept", "application/vnd.github+json")
            conn.setRequestProperty("User-Agent", "Tetheron/$appVersion")
            if (etag != null) conn.setRequestProperty("If-None-Match", etag)
            when (val code = conn.responseCode) {
                HttpURLConnection.HTTP_OK -> {
                    val body = readCapped(conn) ?: return false
                    val release = UpdateLogic.parseLatestRelease(body) ?: return false
                    val newEtag = conn.getHeaderField("ETag")?.takeIf { it.length <= MAX_ETAG && it.none(Char::isISOControl) }
                    settings.setUpdateResult(newEtag, release.version.toString(), release.url, System.currentTimeMillis())
                    return true
                }
                HttpURLConnection.HTTP_NOT_MODIFIED -> {
                    settings.setUpdateUnchanged(System.currentTimeMillis())
                    return true
                }
                else -> {
                    TLog.d(TAG, "GitHub answered $code")
                    return false
                }
            }
        } finally {
            conn.disconnect()
        }
    }

    /** The body as text, or null when it is larger than [MAX_BODY]. */
    private fun readCapped(conn: HttpURLConnection): String? = conn.inputStream.use { input ->
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        while (true) {
            val n = input.read(buf)
            if (n < 0) break
            if (out.size() + n > MAX_BODY) return null
            out.write(buf, 0, n)
        }
        out.toString(Charsets.UTF_8.name())
    }

    /** True when the active network has been validated as reaching the internet. */
    private fun online(): Boolean = try {
        val cm = context.getSystemService(ConnectivityManager::class.java)
        val caps = cm.getNetworkCapabilities(cm.activeNetwork)
        caps != null && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) &&
            caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
    } catch (e: SecurityException) {
        false
    }

    /** One notification for each new version. Skipped while the app may not post notifications. */
    private suspend fun notifyOnce(update: UpdateOutcome.Available) {
        if (settings.currentUpdateState().notifiedVersion == update.version) return
        val nm = context.getSystemService(NotificationManager::class.java)
        if (!nm.areNotificationsEnabled()) return
        val open = PendingIntent.getActivity(
            context, NOTIFICATION_ID,
            Intent(Intent.ACTION_VIEW, update.url.toUri()).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val n = NotificationCompat.Builder(context, NotificationChannels.UPDATES)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle(context.getString(R.string.update_available, update.version))
            .setContentText(context.getString(R.string.update_open_release))
            .setContentIntent(open)
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .build()
        try {
            nm.notify(NOTIFICATION_ID, n)
        } catch (e: SecurityException) {
            TLog.w(TAG, "cannot post update notification", e)
            return
        }
        settings.setUpdateNotifiedVersion(update.version)
    }

    private companion object {
        const val TAG = "Update"
        const val NOTIFICATION_ID = 40
        const val FIRST_DELAY_MS = 10 * 60 * 1000L
        const val TICK_MS = 60 * 60 * 1000L
        const val TIMEOUT_MS = 15_000
        const val MAX_BODY = 256 * 1024
        const val MAX_ETAG = 256
    }
}
