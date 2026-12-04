# Sync the clipboard

This guide shows how to share copied text between the desktop and the phone,
what works without extra set-up in each direction, and how to switch the sync
off.

Before you begin: the phone is [paired](pair-devices.md) and connected. Tether
syncs text only.

## What works out of the box

| Direction | X11 session | Wayland session |
|---|---|---|
| Desktop to phone | Automatic. Text you copy reaches the phone, also while the Tether app is closed. | Automatic only while the Tether window has focus. Otherwise [send by hand](#send-and-get-the-clipboard-from-the-command-line). |
| Phone to desktop, sent by hand on the phone | Works. The text lands in the desktop clipboard. | Works. If the Tether window does not have focus, click **Copy** on the message Tether shows. |
| Phone to desktop, automatic | Needs the [adb grants](#make-phone-to-desktop-sync-automatic) or the enhanced tier. | Same, with the **Copy** step above. |

Android does not let a normal app read the clipboard while it is in the
background. That is why the phone-to-desktop direction needs either an action
on the phone or a one-time grant.

## Copy on the desktop, paste on the phone

1. Copy text on the desktop.
2. Paste on the phone.

On Wayland, the Tether window must have focus when you copy. See
[X11 and Wayland](#x11-and-wayland).

## Send the phone's clipboard to the desktop by hand

Copy the text on the phone, then use one of these:

- **Quick Settings tile.** Add the **Send clipboard** tile to the phone's
  Quick Settings panel once, then tap it.
- **Notification action.** Tap **Send clipboard** on Tether's persistent
  "Connected to" notification.
- **Share sheet.** Select text in any app, tap **Share** and choose **Send to
  PC**.

If more than one desktop is connected, the phone asks which one.

The text lands in the desktop clipboard. The **Clipboard sync** row on the
phone's **Overview** tab in the desktop app shows the last text from the phone,
with a button that copies it again.

## Make phone-to-desktop sync automatic

With two one-time grants, text you copy on the phone reaches the desktop
within about a second, while Tether stays in the background.

1. Connect the phone with adb. [Set up the enhanced tier](set-up-enhanced-tier.md)
   shows how.
2. Run on the desktop:

   ```sh
   adb shell pm grant org.tether.android android.permission.READ_LOGS
   adb shell appops set org.tether.android SYSTEM_ALERT_WINDOW allow
   ```

3. Copy text on the phone and paste on the desktop to check.

Android may show a short "Tether pasted from your clipboard" message on the
phone for each copy. The grants survive app updates but not an uninstall.

If the enhanced tier is set up, you do not need the two grants while its
helper runs: the helper reports the phone's clipboard itself.

[Android permissions and grants](../reference/android-permissions.md) lists
every grant and what it allows.

## X11 and Wayland

On X11, any program may read and set the clipboard at any time. Sync works in
both directions whether the Tether window is focused, hidden in the tray or
closed. While the app is closed, the daemon takes over and uses `xclip`; install
it if you want sync without the app:

```sh
sudo apt install xclip
```

On Wayland, a program may read the clipboard only while its window has focus:

- **Desktop to phone** works while the Tether window is focused. The daemon
  cannot cover for a closed or unfocused app. Use
  [`tether-cli clipboard send`](#send-and-get-the-clipboard-from-the-command-line)
  otherwise.
- **Phone to desktop**: when the Tether window does not have focus, the app
  cannot set the clipboard by itself. It shows a "Clipboard from" message in
  its window, or a desktop notification when the window is hidden; click
  **Copy** on it. While the app is closed, the daemon sets the clipboard with
  `wl-copy` (package `wl-clipboard`).

To keep the app running in the tray, switch on **Start Tether in background at
login** in **Preferences**.

## Switch clipboard sync off

On the desktop:

1. Open the main menu and choose **Preferences** (`Ctrl+,`).
2. Under **Clipboard**, set **Sync clipboard** to **Off**, **Desktop to
   phone**, **Phone to desktop** or **Both directions**.

```sh
tether-cli config clipboard-sync off
```

The values are `off`, `to_phone`, `from_phone` and `both`. Without a value,
the command prints the current setting.

On the phone, switch off **Clipboard** in the Tether app's **Settings**. The
desktop then no longer offers the feature for that phone after the next
connection.

## Send and get the clipboard from the command line

Any unique prefix of the device id from `tether-cli devices` works; the
examples use `5b7a`.

Send text to the phone's clipboard:

```sh
tether-cli clipboard 5b7a send "text for the phone"
```

Without text, the command reads standard input, so you can pipe into it. This
sends the current desktop clipboard on Wayland:

```sh
wl-paste | tether-cli clipboard 5b7a send
```

Print the last text the phone sent:

```sh
tether-cli clipboard 5b7a get
```

`send` fails when **Sync clipboard** does not allow the desktop-to-phone
direction. `get` prints the last text the daemon received; it does not ask the
phone for its current clipboard.

## Related pages

- [ADR-0013](../adr/0013-desktop-data-layer-m2.md) records the clipboard
  design and its 2026-11-11 amendment.
- [Privilege tiers and adb](../explanation/privilege-tiers.md) explains why
  some features need a grant.
- [Configuration and files](../reference/configuration.md) describes
  `clipboard_sync`.
