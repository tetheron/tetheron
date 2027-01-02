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
import org.tether.android.enhance.EnhanceFeature
import org.tether.android.features.apps.AppsFeature
import org.tether.android.features.battery.BatteryReporter
import org.tether.android.features.blobs.BlobFeature
import org.tether.android.features.bluetooth.BluetoothFeature
import org.tether.android.features.calls.CallLogFeature
import org.tether.android.features.calls.CallLogRepository
import org.tether.android.features.calls.CallerLookup
import org.tether.android.features.calls.CallsFeature
import org.tether.android.features.calls.SubIds
import org.tether.android.features.blobs.BlobStore
import org.tether.android.features.contacts.ContactsFeature
import org.tether.android.features.contacts.ContactsRepository
import org.tether.android.features.deviceinfo.DeviceInfoFeature
import org.tether.android.features.files.FilesFeature
import org.tether.android.features.media.MediaSessionsFeature
import org.tether.android.features.media.VolumeFeature
import org.tether.android.features.messages.MessagesFeature
import org.tether.android.features.messages.MmsSender
import org.tether.android.features.messages.SmsRepository
import org.tether.android.features.messages.SmsSender
import org.tether.android.features.misc.ClipboardFeature
import org.tether.android.features.misc.ConnectivityFeature
import org.tether.android.features.misc.DndFeature
import org.tether.android.features.misc.RingController
import org.tether.android.features.notifications.NotificationBridge
import org.tether.android.features.notifications.NotificationFeature
import org.tether.android.features.photos.PhotosFeature
import org.tether.android.features.photos.PhotosRepository
import org.tether.android.features.update.UpdateChecker
import org.tether.android.pairing.PairingManager
import org.tether.android.service.NotificationChannels
import org.tether.android.transport.Protocol
import org.tether.android.transport.StreamManager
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

    // ---- Core ----------------------------------------------------------------------------
    val settings: SettingsRepository by lazy { SettingsRepository(app, scope) }
    val trust: TrustedDesktopStore by lazy { TrustedDesktopStore(File(app.filesDir, "trusted_desktops.json"), scope) }
    val discovery: DiscoveryRepository by lazy { DiscoveryRepository(scope) }
    val blobs: BlobStore by lazy { BlobStore(app) }

    // ---- M1 features -----------------------------------------------------------------------
    val notifications: NotificationBridge by lazy { NotificationBridge(app, settings, blobs, scope) }
    val battery: BatteryReporter by lazy { BatteryReporter(app, scope) }
    val deviceInfo: DeviceInfoFeature by lazy { DeviceInfoFeature(app) }
    val notificationFeature: NotificationFeature by lazy { NotificationFeature(notifications, settings, scope) }
    val blobFeature: BlobFeature by lazy { BlobFeature(blobs) }

    // ---- M2 features -----------------------------------------------------------------------
    val streams: StreamManager by lazy { StreamManager(scope, engine = { engine }, dialer = { engine.dialStream(it) }) }
    val smsRepo: SmsRepository by lazy { SmsRepository(app) }
    val smsSender: SmsSender by lazy { SmsSender(app, smsRepo) }
    val mmsSender: MmsSender by lazy { MmsSender(app) }
    val messages: MessagesFeature by lazy { MessagesFeature(app, smsRepo, smsSender, mmsSender, streams, settings, scope) }
    val contacts: ContactsFeature by lazy { ContactsFeature(app, ContactsRepository(app), settings, scope) }
    val media: MediaSessionsFeature by lazy { MediaSessionsFeature(app, blobs, settings, scope) }
    val volume: VolumeFeature by lazy { VolumeFeature(app, scope) }
    val dnd: DndFeature by lazy { DndFeature(app, scope) }
    val ring: RingController by lazy { RingController(app, scope) }
    val connectivity: ConnectivityFeature by lazy { ConnectivityFeature(app, scope) }
    val clipboard: ClipboardFeature by lazy { ClipboardFeature(app, settings) }
    val files: FilesFeature by lazy { FilesFeature(app, streams, settings, scope) }
    val photosRepo: PhotosRepository by lazy { PhotosRepository(app) }
    val photos: PhotosFeature by lazy { PhotosFeature(app, photosRepo, streams, settings, scope) }

    // ---- M3 features (ADR-0015) --------------------------------------------------------------
    val subIds: SubIds by lazy { SubIds(app) }
    val callerLookup: CallerLookup by lazy { CallerLookup(app, blobs, settings) }
    val bluetooth: BluetoothFeature by lazy { BluetoothFeature(app, settings, scope) }
    val calls: CallsFeature by lazy { CallsFeature(app, callerLookup, subIds, settings, scope, peerBtName = { bluetooth.peerName(it) }) }
    val callLog: CallLogFeature by lazy { CallLogFeature(app, CallLogRepository(app, subIds, callerLookup), settings, scope) }

    // ---- M4 (ADR-0016): app side of the enhanced tier -------------------------------------------
    val enhance: EnhanceFeature by lazy { EnhanceFeature(app, scope) }
    val apps: AppsFeature by lazy { AppsFeature(app, blobs, scope) }

    // ---- Update check (ADR-0023) ------------------------------------------------------------------
    val updates: UpdateChecker by lazy { UpdateChecker(app, settings, BuildConfig.VERSION_NAME) }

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
            features = listOf(
                deviceInfo, battery, notificationFeature, blobFeature,
                messages, contacts, media, volume, dnd, ring, connectivity, clipboard, files, photos,
                calls, callLog, bluetooth, enhance, apps,
            ),
            streams = streams,
            capabilities = { Protocol.capabilities(app, settings.state.value) },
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
