// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android

import android.app.Application
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import org.tether.android.core.SettingsRepository
import org.tether.android.core.TLog
import org.tether.android.core.TrustedDesktopStore
import org.tether.android.core.identity.Identity
import org.tether.android.discovery.BeaconDiscovery
import org.tether.android.discovery.DiscoveryRepository
import org.tether.android.discovery.NsdDiscovery
import org.tether.android.features.battery.BatteryReporter
import org.tether.android.features.deviceinfo.DeviceInfoFeature
import org.tether.android.features.notifications.IconCache
import org.tether.android.features.notifications.NotificationBridge
import org.tether.android.features.notifications.NotificationFeature
import org.tether.android.pairing.PairingManager
import org.tether.android.service.NotificationChannels
import org.tether.android.transport.TetherEngine
import org.tether.android.ui.MainActivity
import java.io.File

/**
 * Manual dependency graph. Everything is a process singleton created lazily on
 * first use; [init] is called once from [TetherApp].
 */
object AppGraph {
    lateinit var app: Application
        private set

    val scope = CoroutineScope(
        SupervisorJob() + Dispatchers.Default + CoroutineExceptionHandler { _, e ->
            TLog.e("AppGraph", "uncaught coroutine failure", e)
        },
    )

    private val _identity = MutableStateFlow<Identity?>(null)
    val identityFlow: StateFlow<Identity?> = _identity

    lateinit var identity: Deferred<Identity>
        private set

    val settings: SettingsRepository by lazy { SettingsRepository(app, scope) }
    val trust: TrustedDesktopStore by lazy { TrustedDesktopStore(File(app.filesDir, "trusted_desktops.json"), scope) }
    val discovery: DiscoveryRepository by lazy { DiscoveryRepository(scope) }
    val icons: IconCache by lazy { IconCache(app) }
    val notifications: NotificationBridge by lazy { NotificationBridge(app, settings, icons, scope) }
    val battery: BatteryReporter by lazy { BatteryReporter(app, scope) }
    val deviceInfo: DeviceInfoFeature by lazy { DeviceInfoFeature(app) }
    val notificationFeature: NotificationFeature by lazy { NotificationFeature(notifications, icons, settings, scope) }

    val pairing: PairingManager by lazy {
        PairingManager(
            localDeviceId = { _identity.value?.deviceId ?: "" },
            trust = trust,
            scope = scope,
            onInboundRequest = { peer -> postPairingNotification(peer.name) },
        )
    }

    val engine: TetherEngine by lazy {
        TetherEngine(
            identityDeferred = identity,
            settings = settings,
            trust = trust,
            discovery = discovery,
            pairing = pairing,
            features = listOf(deviceInfo, battery, notificationFeature),
            appVersion = BuildConfig.VERSION_NAME,
            parentScope = scope,
        )
    }

    val nsd: NsdDiscovery by lazy {
        NsdDiscovery(app, discovery, localId = { _identity.value?.deviceId ?: "" }, localName = { currentName() })
    }

    val beacon: BeaconDiscovery by lazy {
        BeaconDiscovery(app, discovery, scope, localId = { _identity.value?.deviceId ?: "" }, localName = { currentName() })
    }

    fun init(application: Application) {
        app = application
        identity = scope.async(Dispatchers.IO) { Identity.load().also { _identity.value = it } }
        scope.launch { settings.current() } // warm the settings state
        trust // start loading
    }

    private fun currentName(): String =
        settings.state.value?.deviceName ?: SettingsRepository.defaultDeviceName(app)

    private fun postPairingNotification(desktopName: String) {
        val nm = app.getSystemService(NotificationManager::class.java)
        val open = PendingIntent.getActivity(
            app, 2, Intent(app, MainActivity::class.java).setAction(MainActivity.ACTION_SHOW_PAIRING),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val n = NotificationCompat.Builder(app, NotificationChannels.PAIRING)
            .setSmallIcon(R.drawable.ic_stat_tether)
            .setContentTitle(app.getString(R.string.pairing_request_title, desktopName))
            .setContentText(app.getString(R.string.pairing_request_text))
            .setContentIntent(open)
            .setAutoCancel(true)
            .setTimeoutAfter(60_000)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .build()
        try {
            nm.notify(PAIRING_NOTIFICATION_ID, n)
        } catch (e: SecurityException) {
            TLog.w("AppGraph", "cannot post pairing notification", e)
        }
    }

    const val PAIRING_NOTIFICATION_ID = 2
}
