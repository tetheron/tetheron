<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Tetheron for Android

The Android side of [Tetheron](../README.md), which connects an Android phone to a Linux desktop.
It carries every phone-side feature: pairing, notifications, messages, contacts,
calls, media, photos, files, clipboard and the enhanced-tier shell helper.
Protocol: [`docs/reference/protocol.md`](../docs/reference/protocol.md);
schemas: [`proto/tether/v1`](../proto/tether/v1) (Kotlin generated at build time by Wire).

## Requirements

- JDK 17 or 21 (`java -version`).
- Android SDK with `platforms;android-35` and `build-tools;35.0.0`
  (`sdkmanager --sdk_root=$HOME/Android/Sdk "platforms;android-35" "build-tools;35.0.0" platform-tools`).
- `android/local.properties` pointing at it (git-ignored):

  ```properties
  sdk.dir=/home/you/Android/Sdk
  ```

- Gradle is fetched by the wrapper (8.11.1). No global Gradle install is needed.

## Build

```sh
cd android
./gradlew :app:testDebugUnitTest      # JVM tests: framing, SAS/QR vectors from docs/reference/protocol.md
./gradlew :app:assembleDebug          # -> app/build/outputs/apk/debug/app-debug.apk
```

Release builds (`:app:assembleRelease`) are minified with R8. They are signed when
`android/keystore.properties` or the `TETHER_KEYSTORE_PATH`, `TETHER_KEYSTORE_PASSWORD`,
`TETHER_KEY_ALIAS` and `TETHER_KEY_PASSWORD` environment variables are present, and
unsigned otherwise; see `docs/contributing/release-process.md`.

## Install

Enable Developer options → USB debugging on the phone (or use `adb pair` for wireless
debugging), then:

```sh
adb install -r app/build/outputs/apk/debug/app-debug.apk
adb shell am start -n org.tether.android/.ui.MainActivity
```

Tether is never published on Google Play; sideloading is the supported path.

## First run / onboarding

1. **Status notification** – `POST_NOTIFICATIONS` for the single silent foreground-service notification.
2. **Notification access** – opens *Settings → Notification access*. See the caveat below.
3. **Battery optimisation** – requests the exemption so the link survives Doze.
4. **Samsung** – shown only on Samsung devices: add Tether under *Settings → Battery →
   Background usage limits → Never sleeping apps*.
5. **Find your PC** – PCs running `tetherd` on the same LAN appear via mDNS and UDP beacons.
   Alternatively *Scan QR* (shown by the desktop app) or *Enter address* (`host[:port]`, default 7360).
6. **Confirm the code** – a 6-digit SAS is shown on both devices; confirm on both.
   The QR path skips this step.
7. **Companion device** – a self-managed CompanionDeviceManager association (exempts the
   listener from Android 15 OTP redaction, improves background eligibility). Optional.

### Restricted settings on sideloaded apps (Android 13+)

Android hides *Notification access* for apps that were not installed by an app store: the
switch is greyed out with a "Restricted setting" toast. To unlock it once:

1. Long-press the Tether icon → **App info** (or Settings → Apps → Tether).
2. Tap the **⋮** menu in the top-right corner.
3. Choose **Allow restricted settings** and confirm.
4. Return to *Notification access* and enable Tether.

The onboarding screen detects a sideloaded install and shows these steps inline.

## Architecture (single `:app` module)

```
org.tether.android
├── AppGraph.kt                 manual DI: process-wide singletons
├── TetherApp.kt                Application; beacons only while in foreground
├── core/                       TLog, hex/sha/hmac helpers, SettingsRepository (DataStore),
│   │                           TrustedDesktopStore (JSON, pinned certs)
│   └── identity/Identity.kt    P-256 key in AndroidKeyStore ("tether-identity"), self-signed cert,
│                               deviceId = sha256(SPKI DER)
├── transport/                  Framing (u32 BE + Envelope, ≤4 MiB), Connection (seq counter),
│   │                           Session (Hello/ping/unpaired gating), TetherEngine (listener on :7360,
│   │                           first-frame routing, dedupe rule, reconnect 1→60 s), Feature API,
│   │                           HoldSet (Disconnect hold, ADR-0012), StreamManager + TempFileSink
│   │                           (secondary TLS streams for bulk data, ADR-0014)
│   └── tls/                    TLS 1.3 + ALPN tether/1 + mutual auth; TOFU trust manager
├── pairing/                    Sas (vectors tested), QrPairingUri, PairingManager (SAS + QR fast path)
├── discovery/                  NsdDiscovery (_tether._tcp), BeaconDiscovery (UDP 7360, multicast lock),
│                               DiscoveryRepository (merged view + manual entries)
├── service/                    TetherService (FGS connectedDevice, START_STICKY), BootReceiver,
│                               NetworkMonitor, NotificationChannels
├── features/
│   ├── update/                 UpdateChecker (daily request to GitHub's releases/latest, ADR-0023)
│   │                           + UpdateLogic (versions, schedule; pure)
│   ├── battery/                BatteryReporter (ACTION_BATTERY_CHANGED)
│   ├── deviceinfo/             DeviceInfoFeature
│   ├── notifications/          NotificationListener (NLS) → NotificationBridge (filter, debounce,
│   │                           actions/replies/dismiss) → NotificationFeature (wire)
│   ├── blobs/                  BlobStore (icons, album art; keeps mime) + BlobFeature
│   ├── messages/               SmsRepository (Telephony providers), MessageDiff (observer diffing),
│   │                           SmsSender, MmsSender + MmsPduEncoder (own M-Send.req), MessagesFeature
│   ├── contacts/               ContactsRepository, VCardWriter, ContactsFeature (delta sync)
│   ├── media/                  MediaSessionsFeature (MediaSessionManager), VolumeFeature
│   ├── misc/                   DndFeature, RingController/RingActivity, ConnectivityFeature,
│   │                           ClipboardFeature (+ background log watcher), ClipboardSendActivity,
│   │                           ClipboardTileService
│   ├── files/                  FilesFeature (offers, MediaStore Downloads sink), DownloadSink
│   ├── photos/                 PhotosRepository (MediaStore), PhotosFeature, MediaDeleteActivity
│   ├── calls/                  CallsFeature (state, commands, routing), CallModel, TetherInCallService
│   │                           (bound with the MANAGE_ONGOING_CALLS app-op), CallLogRepository/Feature,
│   │                           CallerLookup, SubIds
│   ├── bluetooth/              BluetoothFeature (BtIdentity, connect requests), BtIdentityModel
│   ├── apps/                   AppsFeature (launchable apps with icon blobs, AppListChanged); capability `apps`
│   └── share/                  ShareReceiverActivity ("Send to PC" share target)
├── enhance/                    EnhanceFeature (AdbWifiState, AdbWifiRequest, AdbLink), AdbLinkReceiver
│                               (shell-only broadcast, permission DUMP); capability `enhance`
└── ui/                         Compose/M3: onboarding, Find PC, QR scanner (CameraX+ZXing),
                                SAS confirm, CDM, Home (PC cards, sync toggle, per-app switches), Settings
```

### Shell helper (`org.tether.shell`, Milestone 4, ADR-0017)

The same APK carries the enhanced-tier helper. It is not part of the app process: the desktop
starts it through adb as uid 2000 and it talks `proto/tether/v1/shell.proto` over an
`adb reverse` tunnel.

```sh
adb reverse localabstract:tether_<nonce> tcp:<port>
adb shell 'CLASSPATH=$(pm path org.tether.android | sed -n "s/^package://;/base\.apk$/p") \
    exec app_process / org.tether.shell.Main tether_<nonce>'     # one-time token = first line of stdin
```

`Main` (entry, probes, control channel), `Workarounds` + `FakeContext` (system context as
`com.android.shell`), `MirrorSession` (H.264 surface encoder, input records) on a `CaptureTarget`
(the main display, or a virtual display of its own for one app: M4.2), `AudioCapture` (remote
submix or a playback-capture audio policy → Opus), `InputInjector`, `PanelPower` + `CleanUp` (screen off, restored by a detached process if the helper
is killed), `ClipboardBridge`, `Grants` + `GrantTable` (fixed `pm`/`appops`/`cmd` commands),
`ShellProtocol`/`Geometry` (pure, unit tested). No resources, AndroidX or JNI; kept from R8 by
`proguard-rules.pro`. `:hidden-api` holds a compile-only stub of one hidden framework interface.
It logs to stderr as `tether-helper: <I|W|E> text` and exits when stdin or the control
connection closes (exit 0; 1 crash, 2 usage/no token, 3 cannot connect).

`tools/helper_test.py` (Python 3, no dependencies) drives the helper without the daemon on an
attached phone: handshake, grants, clipboard, a mirror saved to an `.h264` file, input, screen off;
`--app <package>` streams one app on a new display (typing trials, resize, `app_closed`), `--audio`
captures each audio source to an Ogg Opus file. `--classpath /data/local/tmp/x.apk` runs the helper
from a pushed APK without installing it.

### Permissions worth knowing

- `QUERY_ALL_PACKAGES` is declared so icons and labels of *any* app that posts a notification
  can be resolved. Tether is sideload-only, so Play's restriction on this permission does not apply.
- Messages and contacts: `READ_SMS`, `SEND_SMS`, `RECEIVE_SMS`, `RECEIVE_MMS`,
  `RECEIVE_WAP_PUSH`, `READ_CONTACTS`, `READ_PHONE_STATE`; photos: `READ_MEDIA_IMAGES`,
  `READ_MEDIA_VIDEO`. Each capability is advertised to the desktop only while its permission
  is granted (docs/reference/protocol.md "Capabilities").
- Calls: `READ_PHONE_STATE`, `ANSWER_PHONE_CALLS`, `CALL_PHONE`, `READ_CALL_LOG`,
  `BLUETOOTH_CONNECT`, `BLUETOOTH_ADVERTISE`, `MODIFY_AUDIO_SETTINGS`. `MANAGE_ONGOING_CALLS`
  (`signature|appop`) is never requested at runtime; allowed once over adb
  (`adb shell appops set org.tether.android MANAGE_ONGOING_CALLS allow`) it makes Telecom bind
  `TetherInCallService`, which is what lets the desktop switch call audio between the PC, the
  earpiece and the loudspeaker (ADR-0015 amendment).
- `MANAGE_EXTERNAL_STORAGE` (opt-in) lets the desktop delete photos without a prompt on the phone.
- `READ_LOGS` and `SYSTEM_ALERT_WINDOW` are never requested at runtime; granted once over adb they
  enable background phone → desktop clipboard sync (ADR-0013 amendment).
- `WRITE_SECURE_SETTINGS` is never requested at runtime; granted over adb (the shell helper's
  `write_secure_settings` grant) it lets the desktop switch Wireless debugging back on (ADR-0016).
- `READ_PHONE_NUMBERS` is declared but never requested. If it is granted out of band
  (`adb shell pm grant org.tether.android android.permission.READ_PHONE_NUMBERS`), `DeviceInfo.phone_number`
  is populated; otherwise it is empty.

## Debugging

```sh
adb logcat -v time | grep -E "Tether\."
# tags: Engine Session Pairing Nsd Beacon NotifBridge Service Streams Messages SmsRepo SmsSend
#       MmsSend Contacts Media Volume Dnd Ring Connectivity Clipboard Files Photos Blobs Enhance Apps
```

The phone's device id is shown under *Settings* in the app; it must match what the desktop shows after pairing.
