# Tetheron

Tetheron connects your Android phone to your Linux desktop. Read and answer
notifications and text messages, take calls through the computer, move files
and photos both ways, share the clipboard and control what is playing on the
phone. After a one-time `adb` set-up, the phone's screen and its apps open in
windows on the desktop and the phone's audio plays on the computer.

It runs over your own network. There is no account and no server in between.

![The Tetheron desktop app showing a connected phone: status, now playing, calls and phone screen](docs/images/desktop/overview.png)

The repository holds two programs:

- the Android app (`android/`, Kotlin and Jetpack Compose, Android 14 or newer)
- the Linux side (`desktop/`, Rust): the daemon `tetherd`, the GTK4/libadwaita
  app `tether` and the command-line client `tether-cli`, shipped as one `.deb`,
  as a tarball with an install script for other distributions, and as an
  AppImage

The project was called Tether until December 2026. Programs, package names and
D-Bus names still use `tether`.

The latest release is **0.6.0**; see the
[releases page](https://github.com/tetheron/tetheron/releases) and the
[changelog](CHANGELOG.md).

## Documentation

The documentation is in [`docs/`](docs/SUMMARY.md) and on
<https://tetheron.github.io/tetheron/>.

| You want to | Start here |
|---|---|
| Get it working for the first time | [Tutorial: connect your phone for the first time](docs/tutorials/first-connection.md) |
| Do one particular thing | [How-to guides](docs/how-to/index.md) |
| Look something up | [Reference](docs/reference/index.md): command line, configuration, permissions, D-Bus API, wire protocol |
| Understand how it works | [Explanation](docs/explanation/index.md) and the [decision records](docs/adr/README.md) |
| Work on Tetheron | [Contributor guide](docs/contributing/index.md) |

## Features

| Area | Available now (0.6.0) | Later |
|---|---|---|
| Notifications | mirror with the app's name, grouped by app, actions, inline reply, dismiss sync, icons, unread badge | per-app badges, quiet hours |
| Messages | SMS/MMS threads with full history, live updates, send SMS and MMS with attachments, dual SIM, search, desktop notifications with reply | RCS (no public API) |
| Contacts | names and photos from the phone, composer autocomplete | |
| Media | now-playing card with art, controls and seek, MPRIS player per phone (keyboard media keys, applets, `playerctl`), phone volume | |
| Photos & files | gallery with thumbnails, open/save/copy/drag-out/delete, download many at once; send files both ways (drag and drop, share sheet, "Send to" in the file manager) to `~/Downloads/Tether` | phone storage mount |
| Clipboard | automatic two-way sync | |
| Device status | battery, charging, low-battery alert, SIM carrier and signal, Wi-Fi, DND toggle, find my phone, model/OS, tray | |
| Calls | answer/decline/hang up/mute from the PC, dialer, call log with missed-call badge, ringtone and media pause; call audio through the PC over Bluetooth hands-free with echo cancellation; switch audio between PC, phone and loudspeaker (one-time adb grant) | in-call keypad (no API for non-dialer apps) |
| Screen (one-time adb set-up) | phone screen in a window with mouse and keyboard, screen off while mirroring, phone apps in their own windows, pin apps to the desktop, phone audio on the PC, phone as webcam (a virtual camera for call apps, over USB or Wi-Fi) | |
| Reach | same LAN (or VPN/mesh via manual address) | self-hosted relay |


Features marked "adb" need USB debugging set up once; the rest work on any
phone. [About privilege tiers and adb](docs/explanation/privilege-tiers.md)
explains the split.

## Install

The desktop packages and the Android app are on the
[releases page](https://github.com/tetheron/tetheron/releases).

The desktop files below are for 64-bit Intel and AMD processors (`amd64`,
`x86_64`). From the release after 0.6.0, each of them also exists for
64-bit ARM, with `arm64` (Debian package) or `aarch64` (tarball, AppImage)
in its name. `uname -m` prints which processor you have.

### Debian, Ubuntu, Linux Mint

On Ubuntu 24.04+, Linux Mint 22+ and Debian 13+, install the `.deb`. `apt`
installs its dependencies:

```sh
sudo apt install ./tether_<version>-1_amd64.deb
systemctl --user daemon-reload && systemctl --user enable --now tetherd.service
sudo ufw allow Tether        # only if ufw is enabled
```

### Arch Linux

On Arch Linux, install
[`tetheron-bin`](https://aur.archlinux.org/packages/tetheron-bin) from the
AUR. It is maintained outside this project, repackages the tarball under
`/usr` and pulls in the dependencies. It is for Intel and AMD processors.
With an AUR helper such as `yay`:

```sh
yay -S tetheron-bin
sudo systemctl enable --now avahi-daemon.service bluetooth.service
systemctl --user daemon-reload && systemctl --user enable --now tetherd.service
```

The tarball below works on Arch Linux too.

### Fedora, Arch Linux and other distributions

For other distributions there is a tarball with an install script,
`tether-<version>-linux-x86_64.tar.gz`. It needs glibc 2.39, GTK 4.14 and
libadwaita 1.5 or newer (Fedora 40+, Arch Linux, openSUSE Tumbleweed).
Install the dependencies first.

Fedora:

```sh
sudo dnf install gtk4 libadwaita avahi android-tools pipewire pipewire-utils \
  wireplumber bluez gstreamer1-plugins-base gstreamer1-plugins-good \
  gstreamer1-plugins-bad-free gstreamer1-plugin-openh264
```

Arch Linux:

```sh
sudo pacman -S --needed gtk4 libadwaita avahi android-tools pipewire pipewire-audio \
  wireplumber bluez gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav
sudo systemctl enable --now avahi-daemon.service bluetooth.service
```

openSUSE Tumbleweed:

```sh
sudo zypper install libgtk-4-1 libadwaita-1-0 avahi android-tools pipewire \
  pipewire-tools pipewire-spa-plugins-0_2 wireplumber bluez \
  gstreamer-plugins-base gstreamer-plugins-good gstreamer-plugins-bad libopenh264-8
sudo systemctl enable --now avahi-daemon.service bluetooth.service
```

Use `libopenh264-8` from the openSUSE OpenH264 repository for video.
The `noopenh264` build is a placeholder. Leap 15.6 is too old for this
tarball.

Then unpack the tarball and run the script. It checks the dependencies,
installs under `/usr/local` and enables the daemon:

```sh
tar -xzf tether-<version>-linux-x86_64.tar.gz
cd tether-<version>-linux-x86_64
sudo ./install.sh
systemctl --user daemon-reload && systemctl --user enable --now tetherd.service
```

If `firewalld` is running, open the ports:

```sh
sudo firewall-cmd --permanent --add-port=7360/tcp --add-port=7360/udp --add-service=mdns
sudo firewall-cmd --reload
```

`sudo /usr/local/bin/tether-uninstall` removes it again. The
[install guide](docs/how-to/install-desktop.md) lists the optional packages,
among them the kernel module for phone as webcam.

### AppImage

From release 0.6.0 there is also
`Tetheron-<version>-x86_64.AppImage`: one file with the daemon, the app and
the command-line tool, GTK 4 and libadwaita included. It needs no `sudo` and
runs on distributions with glibc 2.39, GLib 2.80 and GStreamer 1.24 or
newer. Discovery, the phone's screen and audio use Avahi, `adb`, PipeWire
and the GStreamer plug-ins of the system, as listed above without `gtk4` and
`libadwaita`.

```sh
chmod +x Tetheron-<version>-x86_64.AppImage
./Tetheron-<version>-x86_64.AppImage               # sets itself up for your user at the first start
./Tetheron-<version>-x86_64.AppImage --uninstall   # removes that set-up again
```

[Install the AppImage](docs/how-to/install-appimage.md) has the details,
among them the one step with `sudo` that phone as webcam needs.

To check any download, put `SHA256SUMS` from the release beside it and run
`sha256sum -c SHA256SUMS --ignore-missing`.

### Phone

On the phone (Android 14 or newer), switch on USB debugging, connect the
cable and install the app from the desktop:

```sh
adb install tether-android-<version>.apk
```

Then open Tetheron on both, follow the set-up on the phone and pair by QR
code. The guides cover each step:
[Linux](docs/how-to/install-desktop.md),
[Android](docs/how-to/install-android.md),
[permissions](docs/how-to/set-up-android-permissions.md),
[pairing](docs/how-to/pair-devices.md) and the
[adb set-up for screen mirroring](docs/how-to/set-up-enhanced-tier.md).

The release APK is signed with the project key, SHA-256
`dd87db65274499ba7aab364bce0bf70662dca61de6e2119ba4f97b56288c57cf`.
Tetheron is not on Google Play.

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
pairing and talk over your own network; nothing goes to a server. See
[About the architecture](docs/explanation/architecture.md) and
[About the security model](docs/explanation/security-model.md) for the rest.

## Development

```sh
cd desktop
cargo build --workspace && cargo test --workspace
cargo run -p tether-gtk --features mock -- --mock   # the app with a fake phone

cd ../android
./gradlew :app:testDebugUnitTest :app:assembleDebug
```

The [contributor guide](docs/contributing/index.md) begins with a
[tutorial that builds and runs everything without a phone](docs/contributing/first-build.md).
Before a pull request, read [`CONTRIBUTING.md`](CONTRIBUTING.md) and the
[code of conduct](CODE_OF_CONDUCT.md). Vulnerabilities go through
[`SECURITY.md`](SECURITY.md); questions go to
[Discussions](https://github.com/tetheron/tetheron/discussions).

## Licence

GPL-3.0-or-later; see [`LICENSE`](LICENSE) and [`NOTICE`](NOTICE).

Phone Link and Link to Windows are trademarks of Microsoft. Tetheron is not
affiliated with Microsoft.
