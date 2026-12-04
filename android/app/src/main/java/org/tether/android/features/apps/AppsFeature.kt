// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.apps

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.tether.android.core.TLog
import org.tether.android.features.blobs.BlobStore
import org.tether.android.transport.EngineContext
import org.tether.android.transport.Feature
import org.tether.android.transport.Session
import org.tether.proto.v1.AppInfo
import org.tether.proto.v1.AppList
import org.tether.proto.v1.AppListChanged
import org.tether.proto.v1.Envelope
import java.io.IOException

/**
 * App list for app streaming (docs/reference/protocol.md "App streaming and phone audio", capability
 * `apps`): `AppListRequest` → `AppList` with every app that has a launcher activity, its
 * label and its icon as a PNG blob; `AppListChanged` when a package is added, removed or
 * replaced. Lives in the normal app because labels and icons need a real context;
 * starting an app on a display is the shell helper's job.
 */
class AppsFeature(
    private val context: Context,
    private val blobs: BlobStore,
    private val scope: CoroutineScope,
) : Feature {
    private var engine: EngineContext? = null
    private var registered = false
    private var pendingChange: Job? = null
    private val listLock = Mutex()

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            // An update arrives as REMOVED + ADDED + REPLACED; one notice is enough.
            pendingChange?.cancel()
            pendingChange = scope.launch {
                delay(CHANGE_DEBOUNCE_MS)
                broadcastChanged()
            }
        }
    }

    override fun attach(engine: EngineContext) {
        this.engine = engine
    }

    override suspend fun onPaired(session: Session) {
        if (session.peer?.has(CAPABILITY) == true) register()
    }

    override suspend fun onClosed(session: Session) {
        if (engine?.pairedSessions()?.none { it.peer?.has(CAPABILITY) == true } == true) unregister()
    }

    override suspend fun onMessage(session: Session, envelope: Envelope): Boolean {
        if (envelope.app_list_request == null) return false
        if (session.peer?.has(CAPABILITY) != true) return true
        // Rendering a hundred icons takes a moment the first time; one build at a time.
        val started = System.nanoTime()
        val list = listLock.withLock { withContext(Dispatchers.IO) { build() } }
        TLog.i(TAG, "app list: ${list.size} apps in ${(System.nanoTime() - started) / 1_000_000} ms")
        try {
            session.send { seq -> Envelope(seq = seq, app_list = AppList(apps = list)) }
        } catch (e: IOException) {
            TLog.d(TAG, "AppList to ${session.peer?.name} failed")
        }
        return true
    }

    /** Every package with a MAIN/LAUNCHER activity, sorted by label. */
    fun build(): List<AppInfo> {
        val pm = context.packageManager
        val launcher = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val packages = try {
            pm.queryIntentActivities(launcher, PackageManager.ResolveInfoFlags.of(0))
                .mapNotNull { it.activityInfo?.applicationInfo }
                .filter { it.enabled }
                .distinctBy { it.packageName }
        } catch (e: Exception) {
            TLog.w(TAG, "launcher query failed", e)
            emptyList()
        }
        val apps = packages.map { info ->
            val updated = try {
                pm.getPackageInfo(info.packageName, 0).lastUpdateTime
            } catch (e: PackageManager.NameNotFoundException) {
                0L
            }
            AppInfo(
                package_ = info.packageName,
                label = runCatching { pm.getApplicationLabel(info).toString() }.getOrDefault(info.packageName),
                icon_hash = iconHash(pm, info, updated),
                system = info.flags and ApplicationInfo.FLAG_SYSTEM != 0,
                updated_ms = updated,
            )
        }
        return sortApps(apps)
    }

    /** Icon as a PNG blob; cached per package version so a second request renders nothing. */
    private fun iconHash(pm: PackageManager, info: ApplicationInfo, updated: Long): String {
        val key = "applist:${info.packageName}:$updated"
        blobs.hashForKey(key)?.let { return it }
        return try {
            blobs.put(blobs.render(pm.getApplicationIcon(info), ICON_SIZE)).also { blobs.rememberKey(key, it) }
        } catch (e: Exception) {
            TLog.d(TAG, "icon render failed for ${info.packageName}: ${e.message}")
            ""
        }
    }

    private suspend fun broadcastChanged() {
        for (s in engine?.pairedSessions().orEmpty().filter { it.peer?.has(CAPABILITY) == true }) {
            try {
                s.send { seq -> Envelope(seq = seq, app_list_changed = AppListChanged()) }
            } catch (e: IOException) {
                TLog.d(TAG, "AppListChanged to ${s.peer?.name} failed")
            }
        }
    }

    @Synchronized
    private fun register() {
        if (registered) return
        val filter = IntentFilter().apply {
            addAction(Intent.ACTION_PACKAGE_ADDED)
            addAction(Intent.ACTION_PACKAGE_REMOVED)
            addAction(Intent.ACTION_PACKAGE_REPLACED)
            addAction(Intent.ACTION_PACKAGE_CHANGED) // components enabled or disabled
            addDataScheme("package")
        }
        runCatching { context.registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED) }
            .onSuccess { registered = true }
            .onFailure { TLog.w(TAG, "cannot register package receiver", it) }
    }

    @Synchronized
    private fun unregister() {
        if (!registered) return
        runCatching { context.unregisterReceiver(receiver) }
        registered = false
    }

    companion object {
        const val CAPABILITY = "apps"
        private const val TAG = "Apps"

        /** Same size as notification icons: enough for a launcher grid, about 5-10 kB each. */
        const val ICON_SIZE = BlobStore.ICON_SIZE
        private const val CHANGE_DEBOUNCE_MS = 1_500L

        /** Label order as a user reads it (case-insensitive), package name as the tie-break. */
        fun sortApps(apps: List<AppInfo>): List<AppInfo> =
            apps.sortedWith(compareBy<AppInfo, String>(String.CASE_INSENSITIVE_ORDER) { it.label }.thenBy { it.package_ })
    }
}
