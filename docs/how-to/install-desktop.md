# Install Tetheron on Linux

Tetheron for the desktop is one Debian package, `tether`, published on the
[releases page](https://github.com/tetheron/tetheron/releases). It contains
the daemon `tetherd`, the app `tether` and the command-line tool
`tether-cli`.

## Before you begin

- You need Ubuntu 24.04, Linux Mint 22 or Debian 13, or a newer version of one
  of them, on a 64-bit Intel or AMD processor (`amd64`). See
  [Supported platforms](../reference/supported-platforms.md).
- You need `sudo` rights.

On another distribution,
[build from source](../contributing/build-and-run.md).

## Install the package

1. Download `tether_<version>-1_amd64.deb` from the
   [releases page](https://github.com/tetheron/tetheron/releases).
   `<version>` is the release number, for example `0.4.1`.

2. Install it with `apt`, which also installs the packages it depends on
   (among them `avahi-daemon` for discovery and `adb` for installing the
   phone app and for the enhanced tier):

   ```sh
   sudo apt install ./tether_<version>-1_amd64.deb
   ```

Phone as webcam, which ships with the next release (0.5.0), also needs the
`v4l2loopback` kernel module. The package suggests it but does not install
it. [Use the phone as a webcam](use-phone-as-webcam.md) has the steps.

## Start the daemon

The package enables the daemon for every user. It starts when you log in, and
on demand when the app or `tether-cli` needs it. A session that was already
running during the installation does not know about the daemon yet.

1. Reload the user service manager and start the daemon:

   ```sh
   systemctl --user daemon-reload
   systemctl --user enable --now tetherd.service
   ```

   Logging out and back in has the same effect.

2. Check that it answers:

   ```sh
   tether-cli self
   ```

   The command prints the daemon's name, identity and settings.

If the app shows **Tether service is not running**, click **Start service**.

## Open the firewall

The phone connects to the desktop on TCP port 7360. Discovery uses UDP port
7360 and UDP port 5353. If no firewall is active, skip this section.

If `ufw` is enabled, allow the application profile that the package installs,
and local network discovery:

```sh
sudo ufw allow Tether
sudo ufw allow mdns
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
2. Under **Desktop integration**, switch on **Start Tether in background at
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

1. Download the newer `.deb` from the
   [releases page](https://github.com/tetheron/tetheron/releases).

2. Install it over the old one and restart the daemon:

   ```sh
   sudo apt install ./tether_<version>-1_amd64.deb
   systemctl --user daemon-reload
   systemctl --user restart tetherd.service
   ```

3. Quit the app (**Quit** in the main menu or in the tray menu) and open it
   again.

Pairings and settings are kept. Update the
[phone app](install-android.md#update) to the same release.

## Uninstall

1. Unpair each phone first, so that the phone forgets this desktop too: see
   [Pair and unpair devices](pair-devices.md#unpair).

2. If you switched on **Start Tether in background at login**, switch it off
   in **Preferences**. This removes the autostart entry.

3. Remove the package:

   ```sh
   sudo apt remove tether
   ```

4. If you allowed Tetheron in `ufw`, delete the rule:

   ```sh
   sudo ufw delete allow Tether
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
