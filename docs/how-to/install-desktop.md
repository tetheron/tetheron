# Install Tetheron on Linux

Tetheron for the desktop is published on the
[releases page](https://github.com/tetheron/tetheron/releases) as a Debian
package and as a tarball with an install script for
other distributions. Both contain the daemon `tetherd`, the app `tether` and
the command-line tool `tether-cli`. For Arch Linux there is also a package
on the AUR, made from the tarball and maintained outside this project. From
release 0.6.0 there is an AppImage as well, which needs no `sudo`:
see [Install the AppImage](install-appimage.md).

## Before you begin

- You need `sudo` rights and a 64-bit processor: Intel or AMD (`x86_64`,
  `amd64`) or, from the release after 0.6.0, ARM (`aarch64`, `arm64`).
  `uname -m` prints which one you have. The steps below name the files for
  Intel and AMD. On ARM, take the Debian package whose name ends in
  `_arm64.deb` and the tarball whose name ends in `-linux-aarch64.tar.gz`.
- For the Debian package you need Ubuntu 24.04, Linux Mint 22 or Debian 13,
  or a newer version of one of them.
- For the tarball you need a distribution with systemd, glibc 2.39, GTK 4.14
  and libadwaita 1.5, or newer versions. Fedora 40 and newer, Arch Linux
  and openSUSE Tumbleweed have them.
  See [Supported platforms](../reference/supported-platforms.md).

On a system that fits neither,
[build from source](../contributing/build-and-run.md).

From release 0.6.0, `SHA256SUMS` on the releases page lists every
file of the release. To check a download, put `SHA256SUMS` beside it and
run:

```sh
sha256sum -c SHA256SUMS --ignore-missing
```

## Install the package on Debian, Ubuntu and Linux Mint

1. Download `tether_<version>-1_amd64.deb` from the
   [releases page](https://github.com/tetheron/tetheron/releases).
   `<version>` is the release number, for example `0.5.0`.

2. Install it with `apt`, which also installs the packages it depends on
   (among them `avahi-daemon` for discovery and `adb` for installing the
   phone app and for the enhanced tier):

   ```sh
   sudo apt install ./tether_<version>-1_amd64.deb
   ```

Phone as webcam also needs the
`v4l2loopback` kernel module. The package suggests it but does not install
it. [Use the phone as a webcam](use-phone-as-webcam.md) has the steps.

## Install from the AUR on Arch Linux

On Arch Linux, and on distributions based on it, the AUR package
[`tetheron-bin`](https://aur.archlinux.org/packages/tetheron-bin) is the
simplest way. It is maintained outside this project. It repackages the
tarball under `/usr`, and `pacman` installs the packages it depends on. It
is for Intel and AMD processors. On ARM, use the tarball.

1. Install it with an AUR helper such as `yay`:

   ```sh
   yay -S tetheron-bin
   ```

   Without a helper, build it with `makepkg`:

   ```sh
   git clone https://aur.archlinux.org/tetheron-bin.git
   cd tetheron-bin
   makepkg -si
   ```

2. Start Avahi and Bluetooth. Arch Linux does not start them by default:

   ```sh
   sudo systemctl enable --now avahi-daemon.service bluetooth.service
   ```

The package does not enable the daemon. [Start the daemon](#start-the-daemon)
has the command. For phone as webcam, install the optional packages listed at
the end of the next section.

## Install from the tarball on Fedora, Arch Linux and others

The tarball is published from release 0.5.0 on. Its install script copies the
programs to `/usr/local` and does not install distribution packages, so you
install those first.

1. Install the packages Tetheron needs.

   On Fedora:

   ```sh
   sudo dnf install gtk4 libadwaita avahi android-tools pipewire pipewire-utils \
     wireplumber bluez gstreamer1-plugins-base gstreamer1-plugins-good \
     gstreamer1-plugins-bad-free gstreamer1-plugin-openh264
   ```

   `gstreamer1-plugin-openh264` is the H.264 decoder for the phone screen. It
   comes from the repository `fedora-cisco-openh264`, which Fedora
   Workstation enables by default. If `dnf` does not find the package,
   enable that repository first.

   On Arch Linux, and on distributions based on it:

   ```sh
   sudo pacman -S --needed gtk4 libadwaita avahi android-tools pipewire pipewire-audio \
     wireplumber bluez gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav
   ```

   On openSUSE Tumbleweed:

   ```sh
   sudo zypper install libgtk-4-1 libadwaita-1-0 avahi android-tools pipewire \
     pipewire-tools pipewire-spa-plugins-0_2 wireplumber bluez \
     gstreamer-plugins-base gstreamer-plugins-good gstreamer-plugins-bad libopenh264-8
   ```

   Use `libopenh264-8` from the openSUSE OpenH264 repository for video.
   Check with `rpm -q libopenh264-8`. If the version contains `noopenh264`,
   you have a placeholder. Leap 15.6 is too old for this tarball.

   On another distribution, install its packages for the same components.
   [Supported platforms](../reference/supported-platforms.md#package-dependencies)
   lists what each one is for.

2. Start Avahi and Bluetooth if they are not running. Fedora Workstation
   starts both by default. Arch Linux does not:

   ```sh
   sudo systemctl enable --now avahi-daemon.service bluetooth.service
   ```

3. Download `tether-<version>-linux-x86_64.tar.gz` from the
   [releases page](https://github.com/tetheron/tetheron/releases) and unpack
   it:

   ```sh
   tar -xzf tether-<version>-linux-x86_64.tar.gz
   cd tether-<version>-linux-x86_64
   ```

4. Run the install script:

   ```sh
   sudo ./install.sh
   ```

   The script first checks that the libraries and programs from step 1 are
   there. It stops if a program in the tarball could not start, and prints
   the install command for anything else that is missing. `./install.sh
   --check` runs the check alone, without `sudo`. From the release after
   0.6.0, the script also stops when the tarball is the one for the other
   processor architecture, and names the one to download.

The script enables the daemon for every user, as the Debian package does.
`./install.sh --help` lists its options. The reference page
[Configuration and files](../reference/configuration.md#files-installed-by-the-tarball)
lists the files it installs.

On openSUSE Tumbleweed with the default kernel, the optional webcam
packages are `v4l2loopback-kmp-default` and `v4l2loopback-utils`. The kernel
module must match your running kernel.

These packages are optional:

| Used for | Fedora | Arch Linux |
|---|---|---|
| Clipboard sync while the app is closed | `xclip` (X11) or `wl-clipboard` (Wayland) | `xclip` or `wl-clipboard` |
| **Stay on top** and the call banner above other windows, on X11 | `wmctrl` | `wmctrl` |
| The ringtone for incoming calls | `sound-theme-freedesktop` | `sound-theme-freedesktop` |
| Phone as webcam | `akmod-v4l2loopback`, from [RPM Fusion Free](https://rpmfusion.org/Configuration) | `v4l2loopback-dkms`, `v4l2loopback-utils` and the headers of your kernel, such as `linux-headers` |

## Start the daemon

The Debian package and the tarball's install script enable the daemon for
every user. It starts when you log in, and on demand when the app or
`tether-cli` needs it. A session that was already running during the
installation does not know about the daemon yet. The AUR package leaves
enabling the daemon to you, and the first step below does it.

1. Reload the user service manager and start the daemon:

   ```sh
   systemctl --user daemon-reload
   systemctl --user enable --now tetherd.service
   ```

   Logging out and back in has the same effect.

   Fedora and Arch Linux run the session bus with `dbus-broker`, which does
   not notice a services directory that was created after it started, such
   as `/usr/local/share/dbus-1/services`. The install script tells the bus of
   the user who ran `sudo` to read its service files again. If `tether-cli`
   prints `The name is not activatable` while the daemon is stopped, do it
   yourself, or log out and back in:

   ```sh
   busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig
   ```

   The bus reads `/usr/local/share` only when `XDG_DATA_DIRS` is unset or
   lists it. The install script prints a note when the bus cannot see the
   daemon's service file.

2. Check that it answers:

   ```sh
   tether-cli self
   ```

   The command prints the daemon's name, identity and settings.

If the app shows **Tetheron service is not running**, click **Start service**.

## Open the firewall

The phone connects to the desktop on TCP port 7360. Discovery uses UDP port
7360 and UDP port 5353. If no firewall is active, skip this section.

If `ufw` is enabled, allow the application profile that Tetheron installs,
and local network discovery:

```sh
sudo ufw allow Tether
sudo ufw allow mdns
```

If `firewalld` is running, as on Fedora, open the ports in the active zone:

```sh
sudo firewall-cmd --permanent --add-port=7360/tcp --add-port=7360/udp --add-service=mdns
sudo firewall-cmd --reload
```

With another firewall, allow inbound TCP 7360, UDP 7360 and UDP 5353 from
your local network.

## Open the app

Start **Tetheron** from the applications menu (**Tether** in 0.4.1 and
earlier), or run `tether` in a terminal. With no phone paired, the window
shows **No devices yet**. Continue with
[Install Tetheron on Android](install-android.md) and
[Pair and unpair devices](pair-devices.md).

## Show the tray icon

The tray icon shows the phone's battery level, offers quick actions and keeps
the app running when you close the window. It is on by default. To change
it, open the main menu of the window, choose **Preferences** and change
**Show tray icon** under **Desktop integration**.

![The Preferences dialog of the desktop app](../images/desktop/preferences.png)

GNOME has no tray. The icon appears there only when an AppIndicator
extension is installed and enabled, such as *AppIndicator and
KStatusNotifierItem Support*. Everything else works without it. Cinnamon, KDE
Plasma and other desktops with a tray need nothing extra.

## Start the app in the background at login

The daemon starts at login by itself. The app does not. Start it at login as
well if you want the tray icon and clipboard sync without opening the window.

1. Open **Preferences**.
2. Under **Desktop integration**, switch on **Start Tetheron in background at
   login**.

This adds an autostart entry that runs `tether --background`, which starts
the app with the tray icon and no window. Switch the row off to remove the
entry.

## Find received files

Files that the phone sends are saved to `~/Downloads/Tether`. To change the
folder, open **Preferences** and choose another **Download folder** under
**Files**, or run:

```sh
tether-cli config download-dir <folder>
```

`<folder>` is the full path of the folder.
[Configuration and files](../reference/configuration.md) lists every setting
and path.

## Update

1. Download the newer `.deb` or tarball from the
   [releases page](https://github.com/tetheron/tetheron/releases).

2. Install it over the old one. With the Debian package:

   ```sh
   sudo apt install ./tether_<version>-1_amd64.deb
   ```

   With the tarball, unpack it and run its install script:

   ```sh
   sudo ./install.sh
   ```

   With the AUR package, update it with your AUR helper, for example
   `yay -Syu`, instead of downloading it.

3. Restart the daemon:

   ```sh
   systemctl --user daemon-reload
   systemctl --user restart tetherd.service
   ```

4. Quit the app (**Quit** in the main menu or in the tray menu) and open it
   again.

Pairings and settings are kept. Update the
[phone app](install-android.md#update) to the same release.

## Uninstall

1. Unpair each phone first, so that the phone forgets this desktop too: see
   [Pair and unpair devices](pair-devices.md#unpair).

2. If you switched on **Start Tetheron in background at login**, switch it off
   in **Preferences**. This removes the autostart entry. If a phone stays
   paired, also switch off **Send to phone from the file manager**. This
   removes the entries from the file manager's menu, which the package
   cannot do.

3. Remove the programs. With the Debian package:

   ```sh
   sudo apt remove tether
   ```

   After an installation from the tarball:

   ```sh
   systemctl --user stop tetherd.service
   sudo /usr/local/bin/tether-uninstall
   ```

   After an installation from the AUR:

   ```sh
   systemctl --user disable --now tetherd.service
   sudo pacman -R tetheron-bin
   ```

4. If you allowed Tetheron in the firewall, delete the rule. For `ufw`:

   ```sh
   sudo ufw delete allow Tether
   ```

   For `firewalld`:

   ```sh
   sudo firewall-cmd --permanent --remove-port=7360/tcp --remove-port=7360/udp
   sudo firewall-cmd --reload
   ```

Your data stays in place. To delete this desktop's identity, the list of
paired phones and the cached messages and photos as well, remove the three
directories:

```sh
rm -r ~/.local/share/tether ~/.config/tether ~/.cache/tether
```

> [!WARNING]
> Deleting `~/.local/share/tether` deletes this desktop's identity. Every
> phone must be paired again if you reinstall.

Files you received stay in `~/Downloads/Tether`.
