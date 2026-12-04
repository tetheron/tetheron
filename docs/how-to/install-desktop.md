# Install Tether on Linux

This guide installs the `tether` package on the desktop, opens the firewall,
starts the daemon and sets up the tray icon. It also covers updating and
removing the package.

The package contains the daemon `tetherd`, the app `tether` and the
command-line tool `tether-cli`.

## Before you begin

- You need Ubuntu 24.04, Linux Mint 22 or Debian 13, or a newer version of one
  of them. See [Supported platforms](../reference/supported-platforms.md).
- The released package is built for 64-bit Intel and AMD processors
  (`amd64`).
- You need `sudo` rights.

On another distribution, build from source: see
[Build, run and install from source](../contributing/build-and-run.md).

## Install the package

1. Download `tether_<version>-1_amd64.deb` from the
   [releases page](https://github.com/Manas-salian/tether/releases).
   `<version>` is the release number, for example `0.4.1`.

2. Install it with `apt`, which also installs the packages Tether depends on
   (among them `avahi-daemon` for discovery and `adb` for the enhanced tier):

   ```sh
   sudo apt install ./tether_<version>-1_amd64.deb
   ```

There is no apt repository yet. To update, you download and install the next
package yourself; see [Update](#update).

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
The button runs `systemctl --user start tetherd.service`.

## Open the firewall

The phone connects to the desktop on TCP port 7360. Discovery uses UDP port
7360 and mDNS (UDP port 5353).

If `ufw` is enabled, allow the application profile that the package installs,
and mDNS:

```sh
sudo ufw allow Tether
sudo ufw allow mdns
```

If you use another firewall, allow inbound TCP 7360, UDP 7360 and UDP 5353
from your local network.

If no firewall is active, skip this section.

## Open the app

Start **Tether** from the applications menu, or run `tether` in a terminal.
With no phone paired, the window shows **No devices yet**. Continue with
[Install Tether on Android](install-android.md) and
[Pair and unpair devices](pair-devices.md).

## Show the tray icon

The tray icon shows the phone's battery level and offers quick actions. It
also keeps Tether running when you close the window. It is switched on by
default.

To switch it off or on again:

1. Open the main menu of the Tether window and choose **Preferences**.
2. Under **Desktop integration**, change **Show tray icon**.

![The Preferences dialog of the desktop app](../images/desktop/preferences.png)

On GNOME, the tray icon appears only when an AppIndicator extension is
installed and enabled, such as *AppIndicator and KStatusNotifierItem Support*.
GNOME itself has no tray. Without the extension Tether still works, and
desktop notifications still arrive; only the icon is missing.

Cinnamon, KDE Plasma and other desktops with a tray need nothing extra.

## Start Tether in the background at login

The daemon starts at login by itself. The app does not. Start the app at login
as well if you want the tray icon and clipboard sync without opening the
window.

1. Open **Preferences**.
2. Under **Desktop integration**, switch on **Start Tether in background at
   login**.

Tether adds an autostart entry that runs `tether --background`: the app starts
without a window and shows only the tray icon. Switch the row off to remove
the entry.

[Sync the clipboard](sync-clipboard.md) describes what clipboard sync does
while the app is closed.

## Find received files

Files that the phone sends are saved to `~/Downloads/Tether`.

To change the folder, open **Preferences** and choose another **Download
folder** under **Files**, or use the command line:

```sh
tether-cli config download-dir <folder>
```

Replace `<folder>` with the full path of the folder.
[Configuration and files](../reference/configuration.md) lists every setting
and every path Tether uses.

## Prepare for phone as webcam

Phone as webcam ships with the next release, 0.5.0. It needs the
`v4l2loopback` kernel module, which the package suggests but does not install.
[Use the phone as a webcam](use-phone-as-webcam.md) has the steps.

## Update

1. Download the newer `.deb` from the
   [releases page](https://github.com/Manas-salian/tether/releases).

2. Install it over the old one and restart the daemon, so that the new version
   runs:

   ```sh
   sudo apt install ./tether_<version>-1_amd64.deb
   systemctl --user daemon-reload
   systemctl --user restart tetherd.service
   ```

3. Quit the app (**Quit** in the main menu or in the tray menu) and open it
   again.

Pairings and settings are kept. Update the phone app to the same release; see
[Install Tether on Android](install-android.md). The
[changelog](../reference/changelog.md) lists what each release changes.

## Uninstall

1. Unpair each phone first, so that the phone forgets this desktop too: see
   [Pair and unpair devices](pair-devices.md).

2. If you switched on **Start Tether in background at login**, switch it off
   in **Preferences**. This removes the autostart entry.

3. Remove the package:

   ```sh
   sudo apt remove tether
   ```

4. If you allowed Tether in `ufw`, delete the rule:

   ```sh
   sudo ufw delete allow Tether
   ```

Removing the package leaves your data in place. To delete it as well,
including this desktop's identity, the list of paired phones and the cached
messages and photos, remove Tether's three directories:

```sh
rm -r ~/.local/share/tether ~/.config/tether ~/.cache/tether
```

> [!WARNING]
> Deleting `~/.local/share/tether` deletes this desktop's identity. Every
> phone must be paired again if you reinstall Tether.

Files you received stay in `~/Downloads/Tether`.
