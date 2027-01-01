# Supported platforms

The systems Tetheron runs on, what each feature needs, and what has been
tested. Entries marked **0.6.0** are new in that release, which is the
latest.

## Tested on

The project tests on one computer and one phone. What users have tested
on other systems follows the table.

| | Tested |
|---|---|
| Distribution | Linux Mint 22.2, x86-64 |
| Session | Cinnamon on X11 |
| Graphics | NVIDIA, decoder `nvh264dec` |
| Bluetooth adapter | Realtek RTL8852BU |
| Component versions | GTK 4.14, libadwaita 1.5, GStreamer 1.24, PipeWire 1.0.5, WirePlumber 0.4.17, BlueZ 5.72, adb 35.0.0, v4l2loopback 0.12.7 (0.5.0) |
| Phone | Samsung Galaxy A55 |
| Android 16, One UI 8.5 (releases 0.1.0 to 0.4.1) | Pairing, notifications, messages (SMS send and receive, MMS receive), contacts, photos, files, clipboard, media, phone controls, calls and call audio, enhanced set-up over USB and Wireless debugging, whole-screen mirroring, one app in its own window |
| Android 17 | Phone as webcam (0.5.0) over USB and Wireless debugging. Other features were not tested again after the phone's update. |

### Tested by users

A user tested the files for 64-bit ARM before their first release
([issue 40](https://github.com/tetheron/tetheron/issues/40), December 2026).
They were the files the project's automated builds made from the source
after 0.6.0.

| | Tested |
|---|---|
| Computer | Apple MacBook Pro 14" with M1 Pro, `aarch64`, kernel with 16 KiB pages |
| Distribution | Aurora Fedora Remix 45 |
| Session | GNOME on Wayland |
| Phone | Motorola Edge 70, Android 17, over Wi-Fi |
| Tarball | `install.sh --check` passes, the install works, the three programs start |
| AppImage | `--version` and `--check` pass, `cli devices` reaches the daemon |
| Works | Discovery and pairing, notifications, conversations and contacts, call log, list of apps, photos (list, thumbnails, downloads), a file from the desktop to the phone, clipboard from the desktop to the phone, an outgoing call, the app's window and tray icon |
| Reported working, needs testing | The enhanced tier. The user set it up afterwards and reported that it works, without saying which of its parts (mirroring, app windows, phone audio, webcam) were used. |
| Not tried | Call audio over Bluetooth, sending an SMS, clipboard from the phone to the desktop |

Not tested, which does not mean known to fail:

- Other distributions, other desktop environments, and Wayland sessions
  beyond the user's test above.
- On 64-bit ARM (`aarch64`, `arm64`): the Debian package on a computer,
  each part of the enhanced tier, and everything in the row "Not tried"
  above. The files are built and
  unit-tested on an ARM machine by the project's automated builds, which
  also start the three programs.
- The AppImage on any distribution other than Linux Mint 22.2, its start
  by the user service manager at login, and its webcam set-up.
- The tarball and its install script on Fedora itself. The project ran
  the script on Linux Mint only; users ran it on Arch Linux and on Aurora
  Fedora Remix.
- VA-API decoders (Intel, AMD), other Bluetooth adapters, a Bluetooth
  headset as the call audio device, WirePlumber 0.5.
- Android 14 and 15 on a device, and phones of other manufacturers apart
  from the user's test above.
- MMS send on a mobile network.
- The **Apps** tab, pinning an app and phone audio playback on the desktop,
  on a phone. Their parts passed automated tests.
- Switching Wireless debugging back on after a phone restart.
- Samsung Auto Blocker.
- Webcam (0.5.0): a locked phone, the camera privacy switch, creating the
  virtual camera through the installed service, creating it at every boot.

## Desktop

### Distributions and architecture

The desktop side is published in three forms: a Debian package, `tether`,
from release 0.5.0 a tarball with an install script, and from release 0.6.0
an AppImage. All are on the
[GitHub releases page](https://github.com/tetheron/tetheron/releases) and
nowhere else.

Each form exists for two processor architectures. `uname -m` prints the
one of your computer. The files for 64-bit ARM come with the release after
0.6.0.

| Architecture | Debian package | Tarball | AppImage |
|---|---|---|---|
| x86-64, Intel and AMD (`x86_64`, `amd64`) | `tether_<version>-1_amd64.deb` | `tether-<version>-linux-x86_64.tar.gz` | `Tetheron-<version>-x86_64.AppImage` |
| 64-bit ARM (`aarch64`, `arm64`), after 0.6.0 | `tether_<version>-1_arm64.deb` | `tether-<version>-linux-aarch64.tar.gz` | `Tetheron-<version>-aarch64.AppImage` |

The files for both architectures hold the same programs, are built the
same way and need the same versions of the system's libraries. The rows of
the next table apply to both, with two exceptions: the AUR package is for
x86-64 only, and the ARM files were tested by one user, not by the project
([Tested by users](#tested-by-users)). The ARM programs are linked for kernels with
pages of up to 64 KiB, which covers the 16 KiB pages of Linux on Apple
silicon.

| Distribution | Status |
|---|---|
| Linux Mint 22.x (Ubuntu 24.04 base) | Supported, Debian package |
| Ubuntu 24.04 and newer, and derivatives | Supported, Debian package. The package is built on Ubuntu 24.04. |
| Debian 13 and newer | Supported, Debian package |
| Fedora 40 and newer | Tarball (0.5.0). Not tested on Fedora itself; a user installed it on Aurora Fedora Remix 45 on ARM. |
| Arch Linux and derivatives | AUR package `tetheron-bin`, maintained outside this project and for x86-64 only, or the tarball (0.5.0). The tarball was tested by a user on Arch Linux with Hyprland. |
| openSUSE Tumbleweed | Tarball. Not tested on a full desktop. Leap 15.6 does not meet the library requirements. |
| Other distributions with systemd, glibc 2.39, GTK 4.14 and libadwaita 1.5, or newer | Tarball (0.5.0). You find the dependencies' package names yourself. |
| Distributions with glibc 2.39, GLib 2.80 and GStreamer 1.24, or newer | AppImage (from 0.6.0). GTK 4 and libadwaita are inside the file. Tested on Linux Mint 22.2 and in an Ubuntu 24.04 container only. |
| Older distributions, and architectures other than the two above (32-bit ARM, RISC-V) | Nothing published. [Build from source](../contributing/build-and-run.md). |

The programs in the tarball are the ones in the Debian package. They are
built on Ubuntu 24.04 and need at least its versions of glibc, GTK and
libadwaita. [Install Tetheron on Linux](../how-to/install-desktop.md) has
the steps for both forms.

The AppImage holds the same three programs, GTK 4.14, libadwaita 1.5 and the
libraries only those two need. It takes the C library, the graphics, font
and audio libraries, GLib, GStreamer with its plug-ins, gdk-pixbuf, cairo
and pango from the system, and `adb`, Avahi, PipeWire and BlueZ as the
packages do. It mounts itself with FUSE (`fusermount`), or unpacks itself
to `/tmp` when started with `--appimage-extract-and-run`. Phone as webcam
needs one command with `sudo`. [Install the AppImage](../how-to/install-appimage.md)
has the steps.

A Flatpak is planned ([Roadmap](../roadmap.md)).

### Session type

Tetheron runs in X11 and Wayland sessions, with these differences:

| Behaviour | X11 | Wayland |
|---|---|---|
| Clipboard, phone to desktop, app running | Set at once | Set at once while the app's window has focus. Otherwise the app shows a notification or a toast with a **Copy** action. |
| Clipboard, phone to desktop, app not running | The daemon sets it with `xclip` | The daemon sets it with `wl-copy` |
| Clipboard, desktop to phone, app running | Sent on every change | Sent only while the app's window has focus |
| Clipboard, desktop to phone, app not running | The daemon reads the clipboard once a second with `xclip` | Not available |
| **Stay on top** in mirror windows | Available when `wmctrl` is installed | Not available |
| Incoming-call banner kept above other windows | When `wmctrl` is installed | No |
| Pinned phone apps grouped under their own icon | Window class `tether-<device8>-<package>` | Application id of the same name |

### Desktop environment

The app uses GTK 4 and libadwaita and does not depend on one desktop
environment.

| Feature | Requirement |
|---|---|
| Tray icon | A StatusNotifierItem host. Cinnamon and KDE Plasma have one. GNOME needs an AppIndicator extension. Without a host the app runs without a tray icon. |
| Desktop notifications | A notification server (`org.freedesktop.Notifications`). Action buttons need a server that supports actions. |
| Reply inside the notification | A server that announces `inline-reply` (KDE Plasma). On other servers **Reply** opens the reply box of the app. |
| Media keys and media applets for the phone | An MPRIS client in the desktop environment |
| Start at login | Support for XDG autostart entries |

### Package dependencies

| Package | Relation | Used for |
|---|---|---|
| Shared libraries found at build time (`$auto`) | Depends | GLib, GTK, D-Bus, GStreamer and system libraries the programs link to |
| `libgtk-4-1`, `libadwaita-1-0` | Depends | The app |
| `avahi-daemon` | Depends | mDNS discovery of phones, discovery of Wireless debugging |
| `adb` | Depends | Enhanced tier |
| `pipewire-bin`, `libspa-0.2-bluetooth` | Depends | Call audio over Bluetooth, ringtone, echo cancellation |
| `gstreamer1.0-plugins-base`, `gstreamer1.0-plugins-good`, `gstreamer1.0-gl` | Depends | Screen mirroring, app windows, phone audio, webcam (0.5.0) |
| `ufw` | Recommends | The firewall profile `Tether` |
| `bluez` | Recommends | Bluetooth pairing and the hands-free link for calls. Without it the daemon does not announce the `bluetooth` capability. |
| `wireplumber` | Recommends | Call audio routing |
| `gstreamer1.0-plugins-bad` | Recommends | H.264 parser (required for mirroring and webcam) and hardware decoders |
| `gstreamer1.0-libav` | Recommends | Software H.264 decoder |
| `v4l2loopback-dkms` (0.5.0) | Suggests | Kernel module for the virtual camera. Installs DKMS, kernel headers and a compiler. |
| `v4l2loopback-utils` (0.5.0) | Suggests | `v4l2loopback-ctl`, used to add a device to a module that is already loaded (v4l2loopback 0.13 and newer) |

`apt` installs dependencies and, unless told otherwise, recommended
packages. It does not install suggested packages.

The tarball's install script installs no packages. It checks for them and
prints the install command. These are the packages of Fedora, Arch Linux and
openSUSE Tumbleweed that match the Debian ones. The app and daemon read
`/etc/os-release` and name the package for that distribution when a
component is missing. Outside these four families the message describes
the component.

| Debian package | Fedora | Arch Linux | openSUSE Tumbleweed |
|---|---|---|---|
| `libgtk-4-1`, `libadwaita-1-0` | `gtk4`, `libadwaita` | `gtk4`, `libadwaita` | `libgtk-4-1`, `libadwaita-1-0` |
| `avahi-daemon` | `avahi` | `avahi` | `avahi` |
| `adb` | `android-tools` | `android-tools` | `android-tools` |
| `pipewire-bin`, `libspa-0.2-bluetooth` | `pipewire`, `pipewire-utils` | `pipewire`, `pipewire-audio` | `pipewire`, `pipewire-tools`, `pipewire-spa-plugins-0_2` |
| `wireplumber`, `bluez` | `wireplumber`, `bluez` | `wireplumber`, `bluez` | `wireplumber`, `bluez` |
| `gstreamer1.0-plugins-base`, `gstreamer1.0-gl` | `gstreamer1-plugins-base` | `gst-plugins-base` | `gstreamer-plugins-base` |
| `gstreamer1.0-plugins-good` | `gstreamer1-plugins-good` | `gst-plugins-good` | `gstreamer-plugins-good` |
| `gstreamer1.0-plugins-bad` | `gstreamer1-plugins-bad-free` | `gst-plugins-bad` | `gstreamer-plugins-bad` |
| `gstreamer1.0-libav` | `gstreamer1-plugin-openh264` (decoder `openh264dec`) | `gst-libav` | `gstreamer-plugins-bad` with `libopenh264-8` from the openSUSE OpenH264 repository (`openh264dec`) |
| `ufw` | `firewalld` is the default firewall. No profile is installed for it. | `ufw` | `firewalld` |
| `v4l2loopback-dkms`, `v4l2loopback-utils` (0.5.0) | `akmod-v4l2loopback` from RPM Fusion Free | `v4l2loopback-dkms`, `v4l2loopback-utils`, kernel headers | `v4l2loopback-kmp-default` (default kernel), `v4l2loopback-utils` |

### What each feature needs

| Feature | Needs on the desktop | Without it |
|---|---|---|
| Discovery | Avahi running, or UDP broadcast on the network. UDP and TCP 7360 open. | Add the phone by address |
| Notifications, messages, contacts, photos, files, media, phone controls | Nothing further | |
| Clipboard with the app closed | `xclip` (X11) or `wl-clipboard` (Wayland). Not installed by the package. | Clipboard sync works only while the app runs |
| Calls: banner, answer, decline, dial, call log | Nothing further | |
| Call audio on the desktop | A Bluetooth adapter, BlueZ, PipeWire with its Bluetooth plugin and the hands-free role (`hfp_hf`), WirePlumber. Tools used: `pw-dump`, `pw-link`, `pw-cli`, `pw-metadata`, `wpctl`. | Call audio stays on the phone |
| Echo cancellation | PipeWire's echo-cancel module (`pipewire` program) | Call audio without echo cancellation |
| Ringtone | `pw-play` or `paplay`, and the sound `/usr/share/sounds/freedesktop/stereo/phone-incoming-call.oga` | No ringtone on the desktop |
| Enhanced tier | `adb` from platform-tools 34.0.0 or newer, with USB or Wireless debugging | Enhanced state `unavailable`. Mirroring, app windows, phone audio and webcam are not offered. |
| Screen mirroring and app windows | GStreamer element `h264parse` (`gstreamer1.0-plugins-bad`) and an H.264 decoder | The mirror window names the missing package |
| Phone audio on the desktop | GStreamer and a PipeWire or PulseAudio sound server | Phone audio state `unsupported` |
| Phone as webcam (0.5.0) | The `v4l2loopback` kernel module, `pkexec` (polkit) for the set-up, the parser and a decoder as for mirroring | Virtual camera state `not_installed` |

H.264 decoders are tried in this order: `vah264dec` (VA-API), `nvh264dec`
(NVIDIA), `v4l2slh264dec`, `avdec_h264` (`gstreamer1.0-libav`),
`openh264dec`. The first that is installed and works is used.

### Minimum versions

| Component | Minimum |
|---|---|
| GTK | 4.14 (Ubuntu 24.04) |
| libadwaita | 1.5 (Ubuntu 24.04) |
| adb (platform-tools) | 34.0.0, enforced by the daemon |
| PipeWire | 1.0 |
| WirePlumber | 0.4.17 |
| GStreamer | 1.20 |
| BlueZ, v4l2loopback (0.5.0) | Not specified |

With v4l2loopback 0.12 the set-up cannot add its device to a module that
another program loaded first. 0.13 and newer can. With Secure Boot the
module must be signed with an enrolled key.

## Phone

| Property | Value |
|---|---|
| Minimum | Android 14 (API level 34, `minSdk`) |
| Target | Android 15 (API level 35, `targetSdk`) |
| Package name | `org.tether.android` |
| Distribution | APK from the [GitHub releases page](https://github.com/tetheron/tetheron/releases). Not on Google Play. |

The enhanced tier checks each of its functions on the phone when the shell
helper starts and hides a function that fails the check
([Privilege tiers and adb](../explanation/privilege-tiers.md)).

### Behaviour that differs by manufacturer

| System | Behaviour |
|---|---|
| Samsung One UI | The system puts apps to sleep regardless of the Android battery setting. The app must be added to **Never sleeping apps**. The set-up wizard shows this step on Samsung phones only. |
| Samsung One UI | Wireless debugging switches off when the phone restarts. The system switches it off again at once on a Wi-Fi network that was not allowed for Wireless debugging. |
| Samsung One UI 6 and newer | Auto Blocker blocks installing APKs from some sources and blocks adb. |
| Samsung One UI 8.5 (Android 16) | The permission for a self-managed companion device association is reserved for system apps. The wizard skips the companion step. See [Android permissions and grants](android-permissions.md). |
| Samsung One UI 8.5 | Call audio switching works only with the `MANAGE_ONGOING_CALLS` grant. The `telecom` command for call companion apps has no effect. |
| Android 13 and newer, all manufacturers | Notification access for an app installed from an APK can be a "restricted setting" that has to be allowed first ([Grant Android permissions](../how-to/set-up-android-permissions.md)). |
