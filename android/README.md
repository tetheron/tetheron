<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Tether for Android

Companion app for [Tether](../docs/roadmap.md), the clean-room Phone Link for Linux.
Milestone 1 scope: discovery, pairing (SAS or QR), notification mirroring with
actions/replies/dismiss, battery and device info. Protocol: [`docs/protocol.md`](../docs/protocol.md);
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
./gradlew :app:testDebugUnitTest      # JVM tests: framing, SAS/QR vectors from docs/protocol.md
./gradlew :app:assembleDebug          # -> app/build/outputs/apk/debug/app-debug.apk
```

Release builds (`:app:assembleRelease`) are minified with R8 but unsigned; add a signing
config before distributing.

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
│   │                           dedupe rule, reconnect 1→60 s), Feature API
│   └── tls/                    TLS 1.3 + ALPN tether/1 + mutual auth; TOFU trust manager
├── pairing/                    Sas (vectors tested), QrPairingUri, PairingManager (SAS + QR fast path)
├── discovery/                  NsdDiscovery (_tether._tcp), BeaconDiscovery (UDP 7360, multicast lock),
│                               DiscoveryRepository (merged view + manual entries)
├── service/                    TetherService (FGS connectedDevice, START_STICKY), BootReceiver,
│                               NetworkMonitor, NotificationChannels
├── features/
│   ├── battery/                BatteryReporter (ACTION_BATTERY_CHANGED)
│   ├── deviceinfo/             DeviceInfoFeature
│   └── notifications/          NotificationListener (NLS) → NotificationBridge (filter, debounce,
│                               actions/replies/dismiss) → NotificationFeature (wire); IconCache + Blob
└── ui/                         Compose/M3: onboarding, Find PC, QR scanner (CameraX+ZXing),
                                SAS confirm, CDM, Home (PC cards, sync toggle, per-app switches), Settings
```

### Permissions worth knowing

- `QUERY_ALL_PACKAGES` is declared so icons and labels of *any* app that posts a notification
  can be resolved. Tether is sideload-only, so Play's restriction on this permission does not apply.
- `READ_PHONE_NUMBERS` is declared but never requested in M1. If it is granted out of band
  (`adb shell pm grant org.tether.android android.permission.READ_PHONE_NUMBERS`), `DeviceInfo.phone_number`
  is populated; otherwise it is empty.

## Debugging

```sh
adb logcat -s Tether.Engine Tether.Session Tether.Pairing Tether.Nsd Tether.Beacon Tether.NotifBridge Tether.Service
```

The phone's device id is shown under *Settings* in the app; it must match what the desktop shows after pairing.
