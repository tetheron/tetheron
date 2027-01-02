// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.core

import android.content.Context
import android.os.Build
import android.provider.Settings as SystemSettings
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.longPreferencesKey
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.core.stringSetPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn

private val Context.dataStore: DataStore<Preferences> by preferencesDataStore(name = "tether_settings")

/** User-facing preferences. */
data class Settings(
    val deviceName: String,
    val runOnBoot: Boolean = true,
    val syncNotifications: Boolean = true,
    /** Forward ongoing / foreground-service notifications too. Off by default per docs/reference/protocol.md. */
    val includeOngoing: Boolean = false,
    val blockedPackages: Set<String> = emptySet(),
    /** Packages that have posted notifications recently (for the per-app list). */
    val recentPackages: Set<String> = emptySet(),
    val onboardingDone: Boolean = false,
    // ---- Milestone 2 feature toggles. Each gates the capability the phone advertises. ----
    val syncMessages: Boolean = true,
    val syncContacts: Boolean = true,
    val syncMedia: Boolean = true,
    val syncPhotos: Boolean = true,
    /** Accept incoming file offers from paired PCs without asking. */
    val autoAcceptFiles: Boolean = true,
    val clipboardEnabled: Boolean = true,
    // ---- Milestone 3 feature toggles (ADR-0015). ----
    val syncCalls: Boolean = true,
    val syncCallLog: Boolean = true,
    val bluetoothEnabled: Boolean = true,
    /** Ask GitHub once a day whether a newer release exists (ADR-0023). Off: no request is made. */
    val updateCheck: Boolean = true,
)

/** What the update check remembers between runs (ADR-0023). Times are epoch milliseconds. */
data class UpdateState(
    val etag: String? = null,
    /** Version of the latest release GitHub named, for example `0.7.0`. */
    val latestVersion: String? = null,
    val releaseUrl: String? = null,
    val lastSuccess: Long? = null,
    val lastFailure: Long? = null,
    /** The last version the user was told about, so that each one is announced once. */
    val notifiedVersion: String? = null,
)

class SettingsRepository(private val context: Context, scope: CoroutineScope) {
    private val store = context.dataStore

    private object Keys {
        val deviceName = stringPreferencesKey("device_name")
        val runOnBoot = booleanPreferencesKey("run_on_boot")
        val syncNotifications = booleanPreferencesKey("sync_notifications")
        val includeOngoing = booleanPreferencesKey("include_ongoing")
        val blockedPackages = stringSetPreferencesKey("blocked_packages")
        val recentPackages = stringSetPreferencesKey("recent_packages")
        val onboardingDone = booleanPreferencesKey("onboarding_done")
        val syncMessages = booleanPreferencesKey("sync_messages")
        val syncContacts = booleanPreferencesKey("sync_contacts")
        val syncMedia = booleanPreferencesKey("sync_media")
        val syncPhotos = booleanPreferencesKey("sync_photos")
        val autoAcceptFiles = booleanPreferencesKey("auto_accept_files")
        val clipboardEnabled = booleanPreferencesKey("clipboard_enabled")
        val syncCalls = booleanPreferencesKey("sync_calls")
        val syncCallLog = booleanPreferencesKey("sync_call_log")
        val bluetoothEnabled = booleanPreferencesKey("bluetooth_enabled")
        val updateCheck = booleanPreferencesKey("update_check")
        val updateEtag = stringPreferencesKey("update_etag")
        val updateLatestVersion = stringPreferencesKey("update_latest_version")
        val updateReleaseUrl = stringPreferencesKey("update_release_url")
        val updateLastSuccess = longPreferencesKey("update_last_success")
        val updateLastFailure = longPreferencesKey("update_last_failure")
        val updateNotifiedVersion = stringPreferencesKey("update_notified_version")
    }

    private val defaultName: String by lazy { defaultDeviceName(context) }

    val flow: Flow<Settings> = store.data.map { p ->
        Settings(
            deviceName = p[Keys.deviceName]?.takeIf { it.isNotBlank() } ?: defaultName,
            runOnBoot = p[Keys.runOnBoot] ?: true,
            syncNotifications = p[Keys.syncNotifications] ?: true,
            includeOngoing = p[Keys.includeOngoing] ?: false,
            blockedPackages = p[Keys.blockedPackages] ?: emptySet(),
            recentPackages = p[Keys.recentPackages] ?: emptySet(),
            onboardingDone = p[Keys.onboardingDone] ?: false,
            syncMessages = p[Keys.syncMessages] ?: true,
            syncContacts = p[Keys.syncContacts] ?: true,
            syncMedia = p[Keys.syncMedia] ?: true,
            syncPhotos = p[Keys.syncPhotos] ?: true,
            autoAcceptFiles = p[Keys.autoAcceptFiles] ?: true,
            clipboardEnabled = p[Keys.clipboardEnabled] ?: true,
            syncCalls = p[Keys.syncCalls] ?: true,
            syncCallLog = p[Keys.syncCallLog] ?: true,
            bluetoothEnabled = p[Keys.bluetoothEnabled] ?: true,
            updateCheck = p[Keys.updateCheck] ?: true,
        )
    }

    /** Hot copy for non-suspending readers (filters, service). Null until the first read completes. */
    val state: StateFlow<Settings?> = flow.stateIn(scope, SharingStarted.Eagerly, null)

    suspend fun current(): Settings = state.value ?: flow.first()

    private val updateFlow: Flow<UpdateState> = store.data.map { p ->
        UpdateState(
            etag = p[Keys.updateEtag],
            latestVersion = p[Keys.updateLatestVersion],
            releaseUrl = p[Keys.updateReleaseUrl],
            lastSuccess = p[Keys.updateLastSuccess],
            lastFailure = p[Keys.updateLastFailure],
            notifiedVersion = p[Keys.updateNotifiedVersion],
        )
    }.distinctUntilChanged()

    /** Hot copy of the update check's state for the settings screen. Null until the first read completes. */
    val updateState: StateFlow<UpdateState?> = updateFlow.stateIn(scope, SharingStarted.Eagerly, null)

    suspend fun currentUpdateState(): UpdateState = updateFlow.first()

    suspend fun setDeviceName(name: String) = store.edit { it[Keys.deviceName] = name.trim() }
    suspend fun setRunOnBoot(v: Boolean) = store.edit { it[Keys.runOnBoot] = v }
    suspend fun setSyncNotifications(v: Boolean) = store.edit { it[Keys.syncNotifications] = v }
    suspend fun setIncludeOngoing(v: Boolean) = store.edit { it[Keys.includeOngoing] = v }
    suspend fun setOnboardingDone(v: Boolean) = store.edit { it[Keys.onboardingDone] = v }
    suspend fun setSyncMessages(v: Boolean) = store.edit { it[Keys.syncMessages] = v }
    suspend fun setSyncContacts(v: Boolean) = store.edit { it[Keys.syncContacts] = v }
    suspend fun setSyncMedia(v: Boolean) = store.edit { it[Keys.syncMedia] = v }
    suspend fun setSyncPhotos(v: Boolean) = store.edit { it[Keys.syncPhotos] = v }
    suspend fun setAutoAcceptFiles(v: Boolean) = store.edit { it[Keys.autoAcceptFiles] = v }
    suspend fun setClipboardEnabled(v: Boolean) = store.edit { it[Keys.clipboardEnabled] = v }
    suspend fun setSyncCalls(v: Boolean) = store.edit { it[Keys.syncCalls] = v }
    suspend fun setSyncCallLog(v: Boolean) = store.edit { it[Keys.syncCallLog] = v }
    suspend fun setBluetoothEnabled(v: Boolean) = store.edit { it[Keys.bluetoothEnabled] = v }
    suspend fun setUpdateCheck(v: Boolean) = store.edit { it[Keys.updateCheck] = v }

    /** GitHub answered with a release: keep it with its ETag. */
    suspend fun setUpdateResult(etag: String?, version: String, releaseUrl: String, now: Long) = store.edit { p ->
        if (etag != null) p[Keys.updateEtag] = etag else p.remove(Keys.updateEtag)
        p[Keys.updateLatestVersion] = version
        p[Keys.updateReleaseUrl] = releaseUrl
        p[Keys.updateLastSuccess] = now
    }

    /** GitHub answered "not modified": the stored release still stands. */
    suspend fun setUpdateUnchanged(now: Long) = store.edit { it[Keys.updateLastSuccess] = now }
    suspend fun setUpdateFailed(now: Long) = store.edit { it[Keys.updateLastFailure] = now }
    suspend fun setUpdateNotifiedVersion(version: String) = store.edit { it[Keys.updateNotifiedVersion] = version }

    suspend fun setPackageEnabled(pkg: String, enabled: Boolean) = store.edit { p ->
        val cur = p[Keys.blockedPackages] ?: emptySet()
        p[Keys.blockedPackages] = if (enabled) cur - pkg else cur + pkg
    }

    suspend fun noteRecentPackage(pkg: String) = store.edit { p ->
        val cur = p[Keys.recentPackages] ?: emptySet()
        if (pkg !in cur) {
            // Keep the set bounded; order is not meaningful for a Set so just cap the size.
            p[Keys.recentPackages] = (cur + pkg).let { if (it.size > 200) it.drop(it.size - 200).toSet() else it }
        }
    }

    companion object {
        fun defaultDeviceName(context: Context): String {
            val global = try {
                SystemSettings.Global.getString(context.contentResolver, "device_name")
            } catch (_: Exception) {
                null
            }
            return global?.takeIf { it.isNotBlank() } ?: Build.MODEL
        }
    }
}
