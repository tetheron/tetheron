# Install the AppImage

The AppImage is one file that holds the daemon `tetherd`, the app `tether`
and the command-line tool `tether-cli`. It runs without installation and
without `sudo`, on distributions that have no package. It is published from
release 0.6.0.

On Debian, Ubuntu and Linux Mint, the
[Debian package](install-desktop.md) is the better choice. It installs
everything it needs and sets up phone as webcam and the firewall profile.

## Before you begin

- You need a 64-bit processor: Intel or AMD (`x86_64`) or, from the release
  after 0.6.0, ARM (`aarch64`). `uname -m` prints which one you have. The
  commands below name the file for Intel and AMD. On ARM, the file's name
  ends in `-aarch64.AppImage`.
- You need a distribution with glibc 2.39, GLib 2.80 and GStreamer 1.24, or
  newer versions. Ubuntu 24.04, Debian 13, Fedora 40, openSUSE Leap 16 and
  Arch Linux have them, and so do newer versions of each.
- GTK 4 and libadwaita are inside the file. The system does not need them.
- Remove a Tetheron that is installed from a package or from the tarball
  first. The AppImage does not set itself up beside one.

## Install what the AppImage takes from the system

The phone's screen, audio and discovery use programs and GStreamer plug-ins
of your distribution. The app starts without them, and the features that
need them say what is missing.

On Fedora:

```sh
sudo dnf install avahi android-tools pipewire pipewire-utils wireplumber bluez \
  gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugins-bad-free \
  gstreamer1-plugin-openh264 fuse3
```

On Arch Linux, and on distributions based on it:

```sh
sudo pacman -S --needed avahi android-tools pipewire pipewire-audio wireplumber bluez \
  gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav fuse3
```

On Debian and Ubuntu:

```sh
sudo apt install avahi-daemon adb pipewire-bin wireplumber bluez libspa-0.2-bluetooth \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad \
  gstreamer1.0-libav gstreamer1.0-gl fuse3
```

Arch Linux does not start Avahi and Bluetooth by default:

```sh
sudo systemctl enable --now avahi-daemon.service bluetooth.service
```

## Download and start

1. Download `Tetheron-<version>-x86_64.AppImage` and `SHA256SUMS` from the
   [releases page](https://github.com/tetheron/tetheron/releases) into the
   same directory. `<version>` is the release number.

2. Check the download:

   ```sh
   sha256sum -c SHA256SUMS --ignore-missing
   ```

   The command prints `OK` for the file.

3. Put the file where it can stay, for example in `~/Applications`, and make
   it executable:

   ```sh
   mkdir -p ~/Applications
   mv Tetheron-<version>-x86_64.AppImage ~/Applications/
   chmod +x ~/Applications/Tetheron-<version>-x86_64.AppImage
   ```

4. Start it, from the file manager or from a terminal:

   ```sh
   ~/Applications/Tetheron-<version>-x86_64.AppImage
   ```

At its first start the app sets Tetheron up for your user. It writes a
service that starts the daemon when you log in, an entry named **Tetheron**
in the application menu, and the commands `tether` and `tether-cli` in
`~/.local/bin`. All of them start the AppImage file where it is. Nothing is
written outside your home directory.

`--install` does the same set-up without opening the app, and `--check`
lists what the system lacks:

```sh
~/Applications/Tetheron-<version>-x86_64.AppImage --check
~/Applications/Tetheron-<version>-x86_64.AppImage --install
```

If `tether-cli` is not found, add `~/.local/bin` to `PATH`.

Continue with [Open the firewall](install-desktop.md#open-the-firewall) and
[Install Tetheron on Android](install-android.md).

## Set up phone as webcam

The virtual camera is created by a helper that runs as root. A file in your
home directory cannot provide it, so this is a separate step with `sudo`:

```sh
sudo ~/Applications/Tetheron-<version>-x86_64.AppImage --install-system
```

The command copies the helper to `/usr/libexec/tether/`, its polkit action
to `/usr/share/polkit-1/actions/` and, where `ufw` is installed, the
firewall profile to `/etc/ufw/applications.d/`. Then follow
[Use the phone as a webcam](use-phone-as-webcam.md).
`--uninstall-system` removes the three files.

## Update

1. Download the new file and make it executable.
2. Delete the old file, or move the new one over it with `mv`.
3. Start the new file once.

The app notices that the file changed, points the set-up at it and restarts
the daemon. The same happens after you move the file to another directory.
Tools such as AppImageUpdate can fetch only the changed parts: the file
names the project's releases as its update source.

## Remove

1. Remove the set-up. This also stops the daemon:

   ```sh
   ~/Applications/Tetheron-<version>-x86_64.AppImage --uninstall
   ```

2. If you ran `--install-system`, remove those files:

   ```sh
   sudo ~/Applications/Tetheron-<version>-x86_64.AppImage --uninstall-system
   ```

3. Delete the AppImage file.

If you deleted the file first, log out and back in, or click **Tetheron**
in the menu once. The set-up removes itself when it finds the file gone.

Settings, pairings and caches stay in `~/.config/tether`,
`~/.local/share/tether` and `~/.cache/tether`.

## If the file does not start

- **`fusermount` is missing, or the file cannot be mounted.** Install
  `fuse3`, or start the file with `--appimage-extract-and-run` as its first
  argument. It then unpacks itself to `/tmp`, which takes about 100 MB
  until the next restart of the computer. A set-up made that way keeps
  starting the programs that way.
- **A library is missing.** Run the file with `--check` in a terminal. The
  distribution is older than the versions under
  [Before you begin](#before-you-begin), or GStreamer is not installed.
- **The app says Tetheron is installed twice.** A package or the tarball is
  installed as well. Remove one of the two.

`--help` lists all options. `--status` shows what is set up and which file
it points at.
