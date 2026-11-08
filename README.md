# Tether

**A clean-room Phone Link for Linux.** Tether connects an Android phone to a
Debian/Ubuntu-family desktop over your own network: notifications with actions
and replies, battery in the tray, and (in coming milestones) SMS/MMS, calls over
Bluetooth, photos, files, media controls, and with `adb` the Samsung-tier
features of screen mirroring and app streaming on any phone. No account, no
cloud, pinned certificates, GPL.

Two products in one repository:

- **Tether for Android** (`android/`): Kotlin + Jetpack Compose, Android 14+
  (`minSdk 34`), sideloaded or via our F-Droid repository.
- **Tether for Linux** (`desktop/`): Rust daemon `tetherd`, GTK4/libadwaita app
  `tether`, and `tether-cli`, shipped as one `.deb`.

Status: **Milestone 1 in progress** (pairing, notifications, battery). See
[`docs/roadmap.md`](docs/roadmap.md) for the plan and
[`docs/feature-parity.md`](docs/feature-parity.md) for where every Phone Link
feature stands.

## Features at a glance

| Area | Milestone 1 (now) | Later |
|---|---|---|
| Notifications | mirror, actions, inline reply, dismiss sync, icons, OTPs via companion association | per-app badges, quiet hours |
| Device status | battery, charging, low-battery alert, model/OS, tray icon | signal/SIM, media controls, DND, ring phone |
| Messages | - | SMS/MMS threads, send/receive, contacts (M2) |
| Calls | - | Bluetooth HFP audio, dialer, call log, transfer (M3) |
| Photos & files | - | gallery, drag-out, send both ways, phone storage mount (M2/M5) |
| Screen | - | mirroring with input and screen-off, app streaming, phone audio, webcam (M4, enhanced tier via adb) |
| Reach | same LAN (or VPN/mesh via manual address) | self-hosted relay (M5) |

Every feature declares a **tier**: *normal* works on any phone; *enhanced* needs
one-time adb set-up (see [ADR-0007](docs/adr/0007-privilege-tiers.md)).

## Architecture

```
  Android phone                                     Linux desktop
 +------------------------------+                  +-----------------------------------------+
 | Tether app (Kotlin/Compose)  |                  |  tetherd  (Rust, systemd --user service) |
 |  NotificationListenerService |   TLS 1.3 / TCP  |   identity + pinning   discovery (Avahi) |
 |  TetherService (FGS          |<================>|   sessions + plugins:  battery, notifs,  |
 |   connectedDevice)           |   port 7360      |   deviceinfo, blobs    pairing (SAS/QR)  |
 |  NsdManager + UDP beacon     |   protobuf       |         |  D-Bus org.tether.Daemon       |
 |  CDM association             |   Envelope       |         v                                |
 |  AndroidKeyStore P-256 key   |                  |  +------------+  +-----------+           |
 +------------------------------+                  |  | tether     |  | tether-cli|           |
            ^                                      |  | GTK4/adw   |  +-----------+           |
            | adb (enhanced tier, M4)              |  | tray (SNI) |  org.freedesktop.        |
            v                                      |  +------------+  Notifications           |
 +------------------------------+                  +-----------------------------------------+
 | org.tether.shell.Main        |  one-time token
 | (same APK, runs as `shell`)  |<------------------- launched by tetherd over adb
 +------------------------------+
```

The wire protocol is `proto/tether/v1/*.proto` (single source of truth for both
sides) framed as length-prefixed protobuf over mutually authenticated TLS 1.3;
see [`docs/protocol.md`](docs/protocol.md). The daemon's D-Bus contract is in
[`docs/dbus-api.md`](docs/dbus-api.md). Design decisions are recorded as ADRs in
[`docs/adr/`](docs/adr/README.md).

## Install

### Linux (Ubuntu 24.04+, Linux Mint 22+, Debian 13+)

Download `tether_<version>_amd64.deb` from the releases page (an apt repository
will follow; see `desktop/packaging/README.md`), then:

```sh
sudo apt install ./tether_<version>_amd64.deb
systemctl --user daemon-reload && systemctl --user enable --now tetherd.service
sudo ufw allow Tether        # only if ufw is enabled; mDNS: sudo ufw allow mdns
tether                       # opens the app; or: tether-cli devices
```

The package depends on `avahi-daemon` (discovery) and `adb` (enhanced tier). The
daemon runs as a systemd user service and is also started on demand over D-Bus.
GNOME users need an AppIndicator extension for the tray icon; notifications work
regardless.

### Android (14 or newer)

Download `tether-android-<version>.apk` from the releases page and install it
("Install unknown apps" must be allowed for your browser), or add Tether's
F-Droid repository. Then follow
[`docs/onboarding-android.md`](docs/onboarding-android.md): notification access
(including "Allow restricted settings" on Android 13+), battery optimisation,
Samsung "never sleeping apps", pairing by QR or six-digit code, and the companion
device dialog. Tether is not and will not be on Google Play.

## Development

Prerequisites on the Linux side: Rust 1.85+, `libgtk-4-dev libadwaita-1-dev
libdbus-1-dev pkg-config build-essential`. No `protoc` is needed (codegen uses
`protox`). Optional: `cargo install cargo-deb`.

```sh
cd desktop
cargo build --workspace
cargo test --workspace
cargo run -p tetherd                 # daemon on the session bus (RUST_LOG=debug for more)
cargo run -p tether-gtk              # the app
cargo run -p tether-cli -- devices
packaging/build-deb.sh               # .deb into target/debian/
```

Android side: JDK 21 and an Android SDK with `platforms;android-35` and
`build-tools;35.0.0` (set `ANDROID_HOME` or `android/local.properties`).

```sh
cd android
./gradlew :app:testDebugUnitTest :app:assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

Both builds run in CI (`.github/workflows/`). Protocol changes touch `proto/`,
the Rust and the Kotlin side in one pull request; shared test vectors live in
`docs/protocol.md`. Read [`CONTRIBUTING.md`](CONTRIBUTING.md) for code style,
DCO sign-off and the ADR process, and [`SECURITY.md`](SECURITY.md) for reporting
vulnerabilities.

## Clean-room statement

Tether reproduces publicly observable behaviour of Microsoft Phone Link and Link
to Windows. It does not reverse-engineer, decompile or interoperate with
Microsoft software or protocols. Phone Link and Link to Windows are trademarks of
Microsoft; Tether is not affiliated with or endorsed by Microsoft.

## Licence

GPL-3.0-or-later for everything in this repository. See [`LICENSE`](LICENSE) and
[ADR-0009](docs/adr/0009-licence.md).
