# Supported platforms

This page lists the systems Tether runs on, what each feature needs, and
what has been tested on real hardware. "Tested" means a person or a test run
used the feature on that system; "not tested" means nobody has, not that it
is known to fail.

Entries marked **0.5.0** are not part of the latest release (0.4.1). They
ship with the next release.

## Desktop

### Distributions

Tether for Linux is distributed as one Debian package, `tether`.

| Distribution | Status |
|---|---|
| Linux Mint 22.x (Ubuntu 24.04 base) | Supported. Tested: all development and release testing was done on Linux Mint 22.2. |
| Ubuntu 24.04 and newer, and derivatives | Supported. The package is built on Ubuntu 24.04. Not tested on Ubuntu itself. |
| Debian 13 and newer | Supported. Not tested. |
| Other distributions (Fedora, Arch, …) | No package. Build from source ([Build, run and install from source](../contributing/build-and-run.md)). Not tested. |

A Flatpak is planned and not available ([Roadmap](../roadmap.md)).

### Architecture

| Architecture | Status |
|---|---|
| x86-64 (`amd64`) | Supported. The released package is built for it. |
| ARM 64-bit (`arm64`) | No package. Not tested. |

### Session type

Tether runs in X11 and Wayland sessions. All testing so far was done in an
X11 session. A Wayland session (GNOME) has not been tested with any release.

| Behaviour | X11 | Wayland |
|---|---|---|
| Clipboard, phone to desktop, app running | Set at once | Set at once while the Tether window has focus. Otherwise the app shows a notification or a toast with a **Copy** action. |
| Clipboard, phone to desktop, app not running | The daemon sets it with `xclip` | The daemon sets it with `wl-copy` |
| Clipboard, desktop to phone, app running | Sent on every change | Sent only while the Tether window has focus |
| Clipboard, desktop to phone, app not running | The daemon reads the clipboard once a second with `xclip` | Not available |
| **Stay on top** in mirror windows | Available when `wmctrl` is installed | Not available |
| Incoming-call banner kept above other windows | When `wmctrl` is installed | No |
| Pinned phone apps grouped under their own icon | Window class `tether-<device8>-<package>` | Application id of the same name. Not tested. |
| Hardware video decoding in mirror windows | Tested with `nvh264dec` | Not tested |

### Desktop environment

Tether uses GTK 4 and libadwaita and does not depend on one desktop
environment. Tested: Cinnamon. Not tested: GNOME, KDE Plasma, Xfce and
others.

| Feature | Requirement |
|---|---|
| Tray icon | A StatusNotifierItem host. Cinnamon and KDE Plasma have one. GNOME needs an AppIndicator extension. Without a host the app runs without a tray icon. |
| Desktop notifications | A notification server (`org.freedesktop.Notifications`). Action buttons need a server that supports actions. |
| Reply inside the notification | A server that announces `inline-reply` (KDE Plasma). On other servers **Reply** opens the reply box of the app. |
| Media keys and media applets for the phone | An MPRIS client in the desktop environment |
| Start at login | Support for XDG autostart entries |

### Packages the `.deb` depends on

`apt` installs these with the package.

| Package | Used for |
|---|---|
| Shared libraries found at build time (`$auto`) | GLib, GTK, D-Bus, GStreamer and system libraries the programs link to |
| `libgtk-4-1`, `libadwaita-1-0` | The app |
| `avahi-daemon` | mDNS discovery of phones; discovery of Wireless debugging |
| `adb` | Enhanced tier |
| `pipewire-bin`, `libspa-0.2-bluetooth` | Call audio over Bluetooth, ringtone, echo cancellation |
| `gstreamer1.0-plugins-base`, `gstreamer1.0-plugins-good`, `gstreamer1.0-gl` | Screen mirroring, app windows, phone audio, webcam (0.5.0) |

Recommended packages (`apt` installs them unless told otherwise):

| Package | Used for |
|---|---|
| `ufw` | The firewall profile `Tether` |
| `bluez` | Bluetooth pairing and the hands-free link for calls. Without it the daemon does not announce the `bluetooth` capability. |
| `wireplumber` | Call audio routing |
| `gstreamer1.0-plugins-bad` | H.264 parser (required for mirroring and webcam) and hardware decoders |
| `gstreamer1.0-libav` | Software H.264 decoder |

Suggested packages (not installed automatically):

| Package | Used for |
|---|---|
| `v4l2loopback-dkms` (0.5.0) | Kernel module for the virtual camera. Installs DKMS, kernel headers and a compiler. |
| `v4l2loopback-utils` (0.5.0) | `v4l2loopback-ctl`, used to add a device to a module that is already loaded (v4l2loopback 0.13 and newer) |

### What each feature needs

| Feature | Needs on the desktop | Without it |
|---|---|---|
| Discovery | Avahi running, or UDP broadcast on the network; UDP and TCP 7360 open | Add the phone by address |
| Notifications, messages, contacts, photos, files, media, phone controls | Nothing further | |
| Clipboard with the app closed | `xclip` (X11) or `wl-clipboard` (Wayland). Not installed by the package. | Clipboard sync works only while the app runs |
| Calls: banner, answer, decline, dial, call log | Nothing further | |
| Call audio on the desktop | A Bluetooth adapter, BlueZ, PipeWire with its Bluetooth plugin and the hands-free role (`hfp_hf`), WirePlumber. Tools used: `pw-dump`, `pw-link`, `pw-cli`, `pw-metadata`, `wpctl`. | Call audio stays on the phone |
| Echo cancellation | PipeWire's echo-cancel module (`pipewire` program) | Call audio without echo cancellation |
| Ringtone | `pw-play` or `paplay`, and the sound `/usr/share/sounds/freedesktop/stereo/phone-incoming-call.oga` | No ringtone on the desktop |
| Enhanced tier | `adb` from platform-tools 34.0.0 or newer; USB or Wireless debugging | Enhanced state `unavailable`; mirroring, app windows, phone audio and webcam are not offered |
| Screen mirroring and app windows | GStreamer element `h264parse` (`gstreamer1.0-plugins-bad`) and an H.264 decoder | The mirror window names the missing package |
| Phone audio on the desktop | GStreamer and a PipeWire or PulseAudio sound server | Phone audio state `unsupported` |
| Phone as webcam (0.5.0) | The `v4l2loopback` kernel module, `pkexec` (polkit) for the set-up, the parser and a decoder as for mirroring | Virtual camera state `not_installed` |

H.264 decoders are tried in this order: `vah264dec` (VA-API), `nvh264dec`
(NVIDIA), `v4l2slh264dec`, `avdec_h264` (`gstreamer1.0-libav`),
`openh264dec`. The first that is installed and works is used.

### Versions

| Component | Minimum | Tested with |
|---|---|---|
| GTK | 4.14 (Ubuntu 24.04) | 4.14 |
| libadwaita | 1.5 (Ubuntu 24.04) | 1.5 |
| adb (platform-tools) | 34.0.0, enforced by the daemon | 35.0.0 |
| PipeWire | 1.0 | 1.0.5 |
| WirePlumber | 0.4.17 | 0.4.17. 0.5 is not tested. |
| BlueZ | not specified | 5.72 |
| GStreamer | 1.20 | 1.24 |
| v4l2loopback (0.5.0) | not specified | 0.12.7 |

With v4l2loopback 0.12 the set-up cannot add its device to a module that
another program loaded first; 0.13 and newer can. With Secure Boot the
module must be signed with an enrolled key.

### Tested desktop hardware

One computer: Linux Mint 22.2, Cinnamon on X11, NVIDIA graphics (decoder
`nvh264dec`, no VA-API), PipeWire 1.0.5 with WirePlumber 0.4.17, a Realtek
RTL8852BU Bluetooth adapter.

Not tested: VA-API decoders (Intel, AMD), other Bluetooth adapters, Bluetooth
headsets as the call audio device.

## Phone

### Android version

| Property | Value |
|---|---|
| Minimum | Android 14 (API level 34, `minSdk`) |
| Target | Android 15 (API level 35, `targetSdk`) |
| Package name | `org.tether.android` |
| Distribution | APK from the release page. Not on Google Play. |

| Android version | Status |
|---|---|
| 14 | Supported. Not tested on a device. |
| 15 | Supported. Not tested on a device. |
| 16 | Supported. Tested (releases 0.1.0 to 0.4.1). |
| 17 | Tested with the webcam (0.5.0) and Wireless debugging. Other features were not tested again after the phone's update. |

The enhanced tier checks each of its functions on the phone when the shell
helper starts and hides a function that fails the check
([Privilege tiers and adb](../explanation/privilege-tiers.md)).

### Tested phones

| Phone | System | Tested |
|---|---|---|
| Samsung Galaxy A55 | Android 16, One UI 8.5 | Pairing, notifications, messages (SMS send and receive, MMS receive), contacts, photos, files, clipboard, media, phone controls, calls and call audio, enhanced set-up over USB and Wireless debugging, whole-screen mirroring, one app in its own window |
| Samsung Galaxy A55 | Android 17 | Phone as webcam (0.5.0) over USB and Wireless debugging |

No other phone and no other manufacturer's Android version has been tested.

### Not tested on any phone

- MMS send on a mobile network.
- The **Apps** tab, pinning an app and phone audio playback on the desktop
  (their parts passed automated tests and tests of the shell helper).
- Switching Wireless debugging back on after a phone restart.
- Samsung Auto Blocker.
- Webcam (0.5.0): a locked phone, the camera privacy switch, creating the
  virtual camera through the installed service, creating it at every boot.

### Behaviour that differs by manufacturer

| System | Behaviour |
|---|---|
| Samsung One UI | The system puts apps to sleep regardless of the Android battery setting. Tether must be added to **Never sleeping apps**. The set-up wizard shows this step on Samsung phones only. |
| Samsung One UI | Wireless debugging switches off when the phone restarts. The system switches it off again at once on a Wi-Fi network that was not allowed for Wireless debugging. |
| Samsung One UI 6 and newer | Auto Blocker blocks installing APKs from some sources and blocks adb. |
| Samsung One UI 8.5 (Android 16) | The permission for a self-managed companion device association is reserved for system apps. The wizard skips the companion step. See [Android permissions and grants](android-permissions.md). |
| Samsung One UI 8.5 | Call audio switching works only with the `MANAGE_ONGOING_CALLS` grant; the `telecom` command for call companion apps has no effect. |
| Android 13 and newer, all manufacturers | Notification access for a sideloaded app is a "restricted setting" that must be allowed first ([Grant Android permissions](../how-to/set-up-android-permissions.md)). |
| Xiaomi HyperOS, others | Not tested. |
