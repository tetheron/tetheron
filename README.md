# Tether

**A clean-room Phone Link for Linux.** Tether connects an Android phone to a
Debian/Ubuntu-family desktop over your own network: notifications with actions
and replies, SMS/MMS messages, contacts, photos, files both ways, media controls
with desktop media keys, two-way clipboard sync, Do Not Disturb, find my phone
and battery in the tray. Calls over Bluetooth and, with `adb`, the Samsung-tier
features of screen mirroring and app streaming on any phone are next. No
account, no cloud, pinned certificates, GPL.

Two products in one repository:

- **Tether for Android** (`android/`): Kotlin + Jetpack Compose, Android 14+
  (`minSdk 34`), sideloaded or via our F-Droid repository.
- **Tether for Linux** (`desktop/`): Rust daemon `tetherd`, GTK4/libadwaita app
  `tether`, and `tether-cli`, shipped as one `.deb`.

Status: **0.4.1 released** (Milestone 4, parts 1 and 2: phone screen, app windows and phone audio through adb), see the
[releases page](https://github.com/Manas-salian/tether/releases) and
[`CHANGELOG.md`](CHANGELOG.md). Phone as webcam (Milestone 4.3) is built and ships with the next release. See
[`docs/roadmap.md`](docs/roadmap.md) for the plan and
[`docs/feature-parity.md`](docs/feature-parity.md) for where every Phone Link
feature stands.

## Features at a glance

| Area | Available now (0.4.1) | Later |
|---|---|---|
| Notifications | mirror, actions, inline reply, dismiss sync, icons, unread badge | per-app badges, quiet hours |
| Messages | SMS/MMS threads with full history, live updates, send SMS and MMS with attachments, dual SIM, search, desktop notifications with reply | RCS (no public API) |
| Contacts | names and photos from the phone, composer autocomplete | |
| Media | now-playing card with art, controls and seek, MPRIS player per phone (keyboard media keys, applets, `playerctl`), phone volume | |
| Photos & files | gallery with thumbnails, open/save/copy/drag-out/delete; send files both ways (drag and drop, share sheet) to `~/Downloads/Tether` | phone storage mount (M5) |
| Clipboard | automatic two-way sync | |
| Device status | battery, charging, low-battery alert, SIM carrier and signal, Wi-Fi, DND toggle, find my phone, model/OS, tray | |
| Calls | answer/decline/hang up/mute from the PC, dialer, call log with missed-call badge, ringtone and media pause; call audio through the PC over Bluetooth hands-free with echo cancellation; switch audio between PC, phone and loudspeaker (one-time adb grant) | in-call keypad (no API for non-dialer apps) |
| Screen (enhanced tier, one-time adb set-up) | phone screen in a window with mouse and keyboard, screen off while mirroring, phone apps in their own windows, pin apps to the desktop, phone audio on the PC; next release: phone as webcam (a virtual camera for call apps, over USB or Wi-Fi) | |
| Reach | same LAN (or VPN/mesh via manual address) | self-hosted relay (M5) |

Every feature declares a **tier**: *normal* works on any phone; *enhanced* needs
one-time adb set-up (see [ADR-0007](docs/adr/0007-privilege-tiers.md)).

## Architecture

```
  Android phone                                     Linux desktop
 +------------------------------+                  +-----------------------------------------+
 | Tether app (Kotlin/Compose)  |                  |  tetherd  (Rust, systemd --user service) |
 |  NotificationListenerService |   TLS 1.3 / TCP  |   identity + pinning   discovery (Avahi) |
 |  TetherService (FGS          |<================>|   sessions + features: notifications,    |
 |   connectedDevice)           |   port 7360      |   messages, contacts, media, files,      |
 |  SMS/MMS, contacts, media,   |   protobuf       |   photos, clipboard   pairing (SAS/QR)   |
 |  MediaStore, clipboard       |   Envelope +     |   SQLite cache per device, MPRIS player  |
 |  NsdManager + UDP beacon     |   bulk streams   |         |  D-Bus org.tether.Daemon       |
 |                              |                  |         v                                |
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
sides) framed as length-prefixed protobuf over mutually authenticated TLS 1.3,
with bulk data (files, photos, MMS attachments) on secondary TLS connections;
see [`docs/protocol.md`](docs/protocol.md). The daemon keeps a SQLite cache per
phone (messages, contacts, photo index) under `~/.local/share/tether/devices/`. The daemon's D-Bus contract is in
[`docs/dbus-api.md`](docs/dbus-api.md). Design decisions are recorded as ADRs in
[`docs/adr/`](docs/adr/README.md).

## Install

### Linux (Ubuntu 24.04+, Linux Mint 22+, Debian 13+)

Download `tether_<version>_amd64.deb` from the
[releases page](https://github.com/Manas-salian/tether/releases) (an apt
repository will follow; see `desktop/packaging/README.md`), then:

```sh
sudo apt install ./tether_<version>_amd64.deb
systemctl --user daemon-reload && systemctl --user enable --now tetherd.service
sudo ufw allow Tether        # only if ufw is enabled; mDNS: sudo ufw allow mdns
tether                       # opens the app; or: tether-cli devices
```

The package depends on `avahi-daemon` (discovery) and `adb` (enhanced tier). The
daemon runs as a systemd user service and is also started on demand over D-Bus.
GNOME users need an AppIndicator extension for the tray icon; notifications work
regardless. Enable "Start Tether in background at login" in the app's preferences so the tray and
clipboard sync run in the background; on X11 the daemon also keeps clipboard sync
going when the app is closed (it uses `xclip`, or `wl-copy` on Wayland).
Received files land in `~/Downloads/Tether`.

### Android (14 or newer)

Download `tether-android-<version>.apk` from the releases page and install it
("Install unknown apps" must be allowed for your browser), or add Tether's
F-Droid repository. Then follow
[`docs/onboarding-android.md`](docs/onboarding-android.md): notification access
(including "Allow restricted settings" on Android 13+), battery optimisation,
Samsung "never sleeping apps", messages and contacts, photos and files, and
pairing by QR or six-digit code. Tether is not and will not be on Google Play.

Three optional features need a one-time grant over `adb` (USB debugging on, phone
connected), because Android does not offer them to normal apps:

```sh
# phone -> desktop clipboard sync while Tether is in the background
adb shell pm grant org.tether.android android.permission.READ_LOGS
adb shell appops set org.tether.android SYSTEM_ALERT_WINDOW allow
# delete photos from the desktop without a confirmation prompt on the phone
adb shell appops set org.tether.android MANAGE_EXTERNAL_STORAGE allow
# switch call audio (this PC / phone / speaker) from the desktop
adb shell appops set org.tether.android MANAGE_ONGOING_CALLS allow
```

The release APK is signed with the project key (signer SHA-256
`dd87db65274499ba7aab364bce0bf70662dca61de6e2119ba4f97b56288c57cf`); a debug
build must be uninstalled before installing it, which means pairing again.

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
cargo run -p tether-cli -- devices   # every feature has a command: tether-cli --help
cargo run -p tether-gtk --features mock -- --mock         # the app against a fake daemon
cargo run -p tether-core --example fake_phone -- --help   # a fake phone for the real daemon
packaging/build-deb.sh               # .deb into target/debian/
```

Android side: JDK 21 and an Android SDK with `platforms;android-35` and
`build-tools;35.0.0` (set `ANDROID_HOME` or `android/local.properties`).

```sh
cd android
./gradlew :app:testDebugUnitTest :app:assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

Both builds run in CI (`.github/workflows/`) on the latest stable Rust; pushing
a `v*` tag builds the `.deb` and a signed APK into a draft GitHub release. Protocol changes touch `proto/`,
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
