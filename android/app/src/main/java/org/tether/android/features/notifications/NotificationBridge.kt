// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.notifications

import android.app.ActivityOptions
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlin.coroutines.coroutineContext
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.features.blobs.BlobStore
import org.tether.proto.v1.NotificationPosted
import java.util.concurrent.ConcurrentHashMap

sealed interface NotificationEvent {
    data class Posted(val notification: NotificationPosted) : NotificationEvent
    data class Removed(val key: String, val reason: Int) : NotificationEvent
}

/**
 * Process-level hub between the system-bound [NotificationListener] and the engine's
 * [NotificationFeature]. Holds the live StatusBarNotification map (needed to fire
 * actions), applies filtering, debounces duplicate posts (50 ms per key) and emits
 * wire-ready events.
 */
class NotificationBridge(
    private val context: Context,
    private val settings: SettingsRepository,
    private val icons: BlobStore,
    private val scope: CoroutineScope,
) {
    private val mapper = NotificationMapper(context, icons)

    private val _listenerConnected = MutableStateFlow(false)
    val listenerConnected: StateFlow<Boolean> = _listenerConnected.asStateFlow()

    private val _events = MutableSharedFlow<NotificationEvent>(extraBufferCapacity = 256, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val events: SharedFlow<NotificationEvent> = _events.asSharedFlow()

    /** Everything the listener currently sees, by key (unfiltered). */
    private val active = ConcurrentHashMap<String, StatusBarNotification>()

    /** Keys we have forwarded and not yet removed. */
    private val forwarded = ConcurrentHashMap.newKeySet<String>()
    private val pending = HashMap<String, Job>()
    @Volatile private var rankingMap: NotificationListenerService.RankingMap? = null

    init {
        // React to blocklist edits: retract newly blocked, post newly allowed.
        scope.launch {
            settings.flow.map { it.blockedPackages }.distinctUntilChanged().collect { blocked ->
                for (key in forwarded.toList()) {
                    val sbn = active[key] ?: continue
                    if (sbn.packageName in blocked) retract(key, 0)
                }
                for (sbn in active.values) {
                    if (sbn.packageName !in blocked && sbn.key !in forwarded && !mapper.shouldSkip(sbn, settings.state.value)) {
                        post(sbn, debounce = false)
                    }
                }
            }
        }
    }

    // ---- Called by NotificationListener ------------------------------------------------

    fun onListenerConnected(current: Array<StatusBarNotification>?, ranking: NotificationListenerService.RankingMap?) {
        rankingMap = ranking
        active.clear()
        current?.forEach { active[it.key] = it }
        _listenerConnected.value = true
        TLog.i(TAG, "listener connected with ${active.size} active notifications")
        scope.launch { for (sbn in active.values) if (!mapper.shouldSkip(sbn, settings.state.value)) post(sbn, debounce = false) }
    }

    fun onListenerDisconnected() {
        _listenerConnected.value = false
    }

    fun onPosted(sbn: StatusBarNotification, ranking: NotificationListenerService.RankingMap?) {
        ranking?.let { rankingMap = it }
        active[sbn.key] = sbn
        if (mapper.shouldSkip(sbn, settings.state.value)) {
            if (forwarded.contains(sbn.key)) retract(sbn.key, 0)
            return
        }
        post(sbn, debounce = true)
    }

    fun onRemoved(sbn: StatusBarNotification, reason: Int) {
        active.remove(sbn.key)
        synchronized(pending) { pending.remove(sbn.key)?.cancel() }
        if (forwarded.remove(sbn.key)) {
            _events.tryEmit(NotificationEvent.Removed(sbn.key, reason))
        }
    }

    // ---- Called by the engine ----------------------------------------------------------

    /** Wire-ready snapshot of everything currently forwarded or forwardable. */
    fun snapshot(): List<NotificationPosted> {
        val s = settings.state.value
        return active.values
            .filterNot { mapper.shouldSkip(it, s) }
            .sortedBy { it.postTime }
            .map { sbn ->
                forwarded.add(sbn.key)
                mapper.map(sbn, rankingFor(sbn.key), update = false)
            }
    }

    fun forwardedKeys(): Set<String> = forwarded.toSet()

    fun dismiss(key: String): Boolean {
        val listener = NotificationListener.instance ?: return false
        return try {
            listener.cancelNotification(key)
            true
        } catch (e: SecurityException) {
            TLog.w(TAG, "cancelNotification denied", e)
            false
        }
    }

    /** index −1 → content intent; otherwise action [index] with optional free-form reply. */
    suspend fun performAction(key: String, index: Int, replyText: String): Boolean = withContext(Dispatchers.Default) {
        val sbn = active[key] ?: return@withContext false
        val n = sbn.notification
        try {
            if (index == -1) {
                val pi = n.contentIntent ?: return@withContext false
                pi.send(context, 0, null, null, null, null, backgroundStartOptions())
                return@withContext true
            }
            val action = n.actions?.getOrNull(index) ?: return@withContext false
            val pi = action.actionIntent ?: return@withContext false
            val remoteInputs = action.remoteInputs
            if (!remoteInputs.isNullOrEmpty() && replyText.isNotEmpty()) {
                val fillIn = Intent()
                val results = Bundle()
                val targets = remoteInputs.filter { it.allowFreeFormInput }.ifEmpty { remoteInputs.take(1) }
                targets.forEach { results.putCharSequence(it.resultKey, replyText) }
                RemoteInput.addResultsToIntent(remoteInputs, fillIn, results)
                RemoteInput.setResultsSource(fillIn, RemoteInput.SOURCE_FREE_FORM_INPUT)
                pi.send(context, 0, fillIn, null, null, null, backgroundStartOptions())
            } else {
                pi.send(context, 0, null, null, null, null, backgroundStartOptions())
            }
            true
        } catch (e: PendingIntent.CanceledException) {
            TLog.w(TAG, "pending intent cancelled for $key")
            false
        } catch (e: Exception) {
            TLog.e(TAG, "action failed for $key", e)
            false
        }
    }

    // ---- Internals -------------------------------------------------------------------

    private fun post(sbn: StatusBarNotification, debounce: Boolean) {
        val key = sbn.key
        synchronized(pending) {
            pending.remove(key)?.cancel()
            pending[key] = scope.launch {
                val self = coroutineContext[Job]
                if (debounce) delay(DEBOUNCE_MS)
                val current = active[key] ?: return@launch
                val update = !forwarded.add(key)
                val mapped = try {
                    withContext(Dispatchers.Default) { mapper.map(current, rankingFor(key), update) }
                } catch (e: Exception) {
                    TLog.e(TAG, "failed to map notification $key", e)
                    return@launch
                }
                _events.tryEmit(NotificationEvent.Posted(mapped))
                val s = settings.state.value
                if (s != null && current.packageName !in s.recentPackages) settings.noteRecentPackage(current.packageName)
                synchronized(pending) { if (pending[key] === self) pending.remove(key) }
            }
        }
    }

    private fun retract(key: String, reason: Int) {
        if (forwarded.remove(key)) _events.tryEmit(NotificationEvent.Removed(key, reason))
    }

    private fun rankingFor(key: String): NotificationListenerService.Ranking? {
        val map = rankingMap ?: return null
        val r = NotificationListenerService.Ranking()
        return if (map.getRanking(key, r)) r else null
    }

    private fun backgroundStartOptions(): Bundle =
        ActivityOptions.makeBasic()
            .setPendingIntentBackgroundActivityStartMode(ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOWED)
            .toBundle()

    private companion object {
        const val TAG = "NotifBridge"
        const val DEBOUNCE_MS = 50L
    }
}
