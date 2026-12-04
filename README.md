# Tether

**A clean-room Phone Link for Linux.** Tether connects an Android phone to a
Debian/Ubuntu-family desktop over your own network: notifications with actions
and replies, SMS/MMS messages, contacts, calls with audio on the PC, photos,
files both ways, media controls with desktop media keys, two-way clipboard
sync, Do Not Disturb, find my phone and battery in the tray. With a one-time
`adb` set-up it also shows the phone screen in a window, opens phone apps in
their own windows and plays the phone's audio on the PC, on any phone. No
account, no cloud, pinned certificates, GPL.

![The Tether desktop app showing a connected phone: status, now playing, calls and phone screen](docs/images/desktop/overview.png)

Two products in one repository:

- **Tether for Android** (`android/`): Kotlin + Jetpack Compose, Android 14+
  (`minSdk 34`), installed from the releases page. It is not on Google Play
  and will not be.
- **Tether for Linux** (`desktop/`): Rust daemon `tetherd`, GTK4/libadwaita app
  `tether`, and `tether-cli`, shipped as one `.deb`.

Status: **0.4.1 released**, see the
[releases page](https://github.com/Manas-salian/tether/releases) and
[`CHANGELOG.md`](CHANGELOG.md). Phone as webcam is built and ships with the
next release. The [roadmap](docs/roadmap.md) has the plan, and
[Features and Phone Link parity](docs/reference/feature-parity.md) shows where
every Phone Link feature stands.

## Documentation

The documentation lives in [`docs/`](docs/SUMMARY.md) and is published as a
website at <https://manas-salian.github.io/tether/>. It is organised by what
you need:

| You want to | Start here |
|---|---|
| Get Tether working for the first time | [Tutorial: connect your phone for the first time](docs/tutorials/first-connection.md) |
| Do one particular thing | [How-to guides](docs/how-to/index.md): install, pair, messages, files, calls, screen mirroring, webcam, troubleshooting |
| Look something up | [Reference](docs/reference/index.md): command line, configuration, permissions, D-Bus API, wire protocol |
| Understand how and why it works | [Explanation](docs/explanation/index.md): architecture, security model, privilege tiers, and the [decision records](docs/adr/README.md) |
| Work on Tether | [Contributor guide](docs/contributing/index.md) |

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
one-time adb set-up (see [ADR-0007](docs/adr/0007-privilege-tiers.md) and
[About privilege tiers and adb](docs/explanation/privilege-tiers.md)).

## Install

The short version; the guides have the detail and the troubleshooting.

**Linux** (Ubuntu 24.04+, Linux Mint 22+, Debian 13+). Download
`tether_<version>-1_amd64.deb` from the
[releases page](https://github.com/Manas-salian/tether/releases), then:

```sh
sudo apt install ./tether_<version>-1_amd64.deb
systemctl --user daemon-reload && systemctl --user enable --now tetherd.service
sudo ufw allow Tether        # only if ufw is enabled
tether                       # opens the app; or: tether-cli devices
```

See [Install Tether on Linux](docs/how-to/install-desktop.md).

**Android** (14 or newer). Download `tether-android-<version>.apk` from the
releases page and install it, then follow the set-up wizard. The release APK is
signed with the project key (signer SHA-256
`dd87db65274499ba7aab364bce0bf70662dca61de6e2119ba4f97b56288c57cf`). See
[Install Tether on Android](docs/how-to/install-android.md) and
[Grant Android permissions](docs/how-to/set-up-android-permissions.md).

Then [pair the two](docs/how-to/pair-devices.md) by QR code or six-digit code.
Screen mirroring, app windows, phone audio and the webcam need the
[enhanced tier set-up](docs/how-to/set-up-enhanced-tier.md).

## How it works

```text
  Android phone                                     Linux desktop
 +------------------------------+                  +-----------------------------------------+
 | Tether app (Kotlin/Compose)  |   TLS 1.3 / TCP  |  tetherd  (Rust, systemd --user service) |
 |  notifications, SMS/MMS,     |<================>|   identity + pinning, discovery,         |
 |  contacts, calls, media,     |   port 7360      |   sessions + features, SQLite cache,     |
 |  photos, files, clipboard    |   protobuf       |   MPRIS, D-Bus org.tether.Daemon         |
 +------------------------------+                  |         |                                |
            ^                                      |  +------------+  +------------+          |
            | adb (enhanced tier)                  |  | tether     |  | tether-cli |          |
            v                                      |  | GTK4 + tray|  +------------+          |
 +------------------------------+                  |  +------------+                          |
 | shell helper (same APK,      |                  +-----------------------------------------+
 | started by tetherd over adb) |
 +------------------------------+
```

The phone and the desktop authenticate each other with certificates pinned at
pairing and talk over your own network; nothing goes to a server. Read
[About the architecture](docs/explanation/architecture.md) and
[About the security model](docs/explanation/security-model.md) for the rest.

## Development

```sh
cd desktop
cargo build --workspace && cargo test --workspace
cargo run -p tether-gtk --features mock -- --mock   # the app against a fake daemon, no phone needed

cd ../android
./gradlew :app:testDebugUnitTest :app:assembleDebug
```

The [contributor guide](docs/contributing/index.md) starts with a
[tutorial that builds and runs Tether without a phone](docs/contributing/first-build.md)
and covers the [development environment](docs/contributing/development-environment.md),
testing, debugging and the release process. Read
[`CONTRIBUTING.md`](CONTRIBUTING.md) before you open a pull request, the
[code of conduct](CODE_OF_CONDUCT.md), [`SECURITY.md`](SECURITY.md) for
reporting vulnerabilities, and [`SUPPORT.md`](SUPPORT.md) for where to ask.

## Clean-room statement

Tether reproduces publicly observable behaviour of Microsoft Phone Link and Link
to Windows. It does not reverse-engineer, decompile or interoperate with
Microsoft software or protocols. Phone Link and Link to Windows are trademarks of
Microsoft; Tether is not affiliated with or endorsed by Microsoft.

## Licence

GPL-3.0-or-later for everything in this repository. See [`LICENSE`](LICENSE) and
[ADR-0009](docs/adr/0009-licence.md).
