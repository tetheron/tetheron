# Troubleshoot

Find the symptom you see and check the causes in the order given. Problems
with one feature are covered in that feature's guide, linked from
[Other features](#other-features). If nothing here helps,
[report a bug](report-a-bug.md).

## Installing

### The phone refuses to install the APK

| Cause | Fix |
|---|---|
| `adb install` finds no device, or says `unauthorized` | Switch on **USB debugging**, unlock the phone and accept its debugging question with **Always allow from this computer**. `adb devices` must list the phone as `device`: see [Install Tetheron on Android](install-android.md) |
| The browser may not install unknown apps | In the dialog, tap **Settings**, switch on **Allow from this source**, go back and tap **Install** |
| Play Protect warns about an unknown app | Choose to install anyway. To be sure of the file, [verify the download](install-android.md#verify-the-download) |
| Samsung Auto Blocker blocks the installation or adb | Switch it off under **Settings → Security and privacy → Auto Blocker** |
| A build signed with a different key is installed (a debug build and a release build) | Uninstall the installed build first, then pair again: see [Install Tetheron on Android](install-android.md#switch-between-a-debug-build-and-a-release-build) |
| The phone runs Android 13 or older | The app needs Android 14 or newer |

### The desktop app says "Tether service is not running"

The daemon `tetherd` is not running in your session.

1. Click **Start service**.
2. If that does not help, start it in a terminal and read the error:

   ```sh
   systemctl --user daemon-reload
   systemctl --user start tetherd.service
   systemctl --user status tetherd.service
   ```

3. Read the daemon's log:

   ```sh
   journalctl --user -u tetherd.service -e
   ```

Right after installing the package, a session that was already open does not
know the service yet. `systemctl --user daemon-reload`, or logging out and in
again, fixes that.

### There is no tray icon

| Cause | Fix |
|---|---|
| GNOME has no tray of its own | Install and enable an AppIndicator extension |
| The tray icon is switched off | Open **Preferences** and switch on **Show tray icon** under **Desktop integration** |
| The app is not running after login | Switch on **Start Tether in background at login** in the same place |

See [Install Tetheron on Linux](install-desktop.md#show-the-tray-icon).

## Finding and pairing

### The phone and the desktop do not find each other

On the phone, **Nearby PCs** stays empty. On the desktop, the phone does not
appear in the sidebar.

| Cause | Fix |
|---|---|
| The devices are on different networks. A phone on mobile data, or on the router's guest network, does not find the desktop | Put both on the same Wi-Fi or wired network |
| The router isolates wireless clients from each other ("AP isolation", "client isolation", guest Wi-Fi) | Switch the isolation off for your network, or use a network without it |
| The firewall on the desktop blocks the connection | Run `sudo ufw allow Tether` and `sudo ufw allow mdns`. With another firewall, open TCP 7360, UDP 7360 and UDP 5353 inbound |
| The router or mesh system drops multicast and broadcast traffic | Pair by QR code, or enter the address by hand: see [Connect across networks](connect-across-networks.md) |
| A VPN on the phone routes traffic away from the local network. Some ad blockers work as a VPN | Exclude the app from the VPN, or switch it off while you pair |
| The phone app is closed. The phone announces itself only while the app is on screen | Open the app on the phone |
| The daemon is not running on the desktop | See the section above |
| The Avahi service is not running on the desktop | Run `systemctl status avahi-daemon`. It must be **active** |
| **Discoverable** is switched off in the desktop's **Preferences** | Switch it on, or pair by QR code |

To see what is announced on the local network, install `avahi-utils` and
run:

```sh
avahi-browse -rt _tether._tcp
```

The list must contain the desktop itself and, while the phone app is open,
the phone. The phone's private DNS setting has no effect.

### Pairing does not complete

The phone shows **Pairing did not complete** and a reason.

| Reason on the phone | Fix |
|---|---|
| **The pairing timed out after 60 seconds.** | Start again and confirm on both devices within a minute |
| **The PC rejected the QR code (it may have expired).** | A QR code is valid for five minutes and works once. Click **New code** on the desktop and scan again |
| **… is already pairing with another device.** | Finish or reject the other pairing on the desktop, then try again |
| **… rejected the pairing.** | Someone chose **Reject** on the desktop. Start again |
| **The connection to … was lost.** | Check the network and the firewall, then start again |
| **Could not reach …** | The phone cannot open a connection to the desktop's address. Check the firewall on the desktop (TCP 7360) and that both devices are on the same network |

### The six-digit codes do not match

Choose **Reject** on both devices and pair by QR code. If the codes differ
again and again, another device on the network is answering in place of your
desktop. Do not confirm.

### The phone says "The PC no longer trusts this phone"

The desktop has removed the pairing, for example because you unpaired while
the phone was out of reach, or deleted the desktop's data. On the phone, tap
**Unpair** on the PC's card, then
[pair again](pair-devices.md#pair-again).

## Permissions on the phone

### The notification access switch is greyed out

Android shows **Restricted setting**, which it can do on Android 13 and newer
for an app that did not come from an app store.
[Allow restricted settings](set-up-android-permissions.md#if-the-switch-is-greyed-out-allow-restricted-settings)
for the app. If **Allow restricted settings** is not in the **⋮** menu, try
to switch on notification access once and look again.

### The companion device step says it is skipped

On some Android builds the registration is reserved for system apps, and the
wizard goes on without it. See
[Grant Android permissions](set-up-android-permissions.md#if-the-step-says-it-is-skipped).

### A tab on the desktop is missing or empty

Each feature appears on the desktop only while its permission is granted on
the phone and its switch is on.

1. On the phone, open the app and tap the **Settings** icon.
2. Under **Features synced to your PC**, find the feature. If it says
   **Permission missing – tap to grant**, tap it and allow the request. If
   its switch is off, switch it on.
3. Tap **Disconnect** and then **Connect** on the PC's card. The change takes
   effect at the next connection.

Right after pairing, messages and photos take up to a minute to fill in.

### The Do not disturb switch on the desktop is disabled

The row says **Grant Tether notification-policy access on the phone to
change this**. On the phone, open the app's **Settings**, tap **Do Not
Disturb access** under **Special access** and allow the app.

### Find my phone does not show over the lock screen

On the phone, open the app's **Settings**, tap **Full-screen alerts** under
**Special access** and allow the app.

## Connection

### The phone stays disconnected

| What you see | Cause | Fix |
|---|---|---|
| Desktop: **Disconnected — press Connect to resume**. Phone: **Disconnected by you** or **Disconnected by the PC** | Someone chose **Disconnect**. Both devices hold until asked ([Disconnect without unpairing](pair-devices.md#disconnect-without-unpairing)) | Click **Connect** on either device |
| Phone: **The PC's Tether was closed – reconnects when it is back** | The daemon on the desktop stopped | Start the daemon. The phone reconnects |
| Phone home screen: **The background service is stopped.** | The phone app's service was stopped | Tap **Start** |
| Desktop: **Paired · offline** | The phone is off, out of range or on another network | Bring it back to the network. See also the next two sections |

### The phone reconnects slowly

After a long interruption the devices wait longer between attempts, up to a
minute. To connect at once, click **Connect** on the desktop or tap
**Connect** on the phone.

### The connection drops when the phone's screen is off

Android or the manufacturer's battery saver is stopping the app.
[Grant Android permissions](set-up-android-permissions.md) has the steps for
the first two checks.

1. Check that battery optimisation is off for the app.
2. On a Samsung phone, check that the app is in **Never sleeping apps** and
   not in **Sleeping apps** or **Deep sleeping apps**. A system update can
   move it back.
3. Check that the phone keeps Wi-Fi on while it sleeps. On a Samsung phone,
   look under **Settings → Connections → Wi-Fi → Advanced**.
4. Check that **Run on boot** is on in the phone app's **Settings**, so that
   the service starts again after a restart or an update.

## Notifications

### No notifications arrive on the desktop

| Cause | Fix |
|---|---|
| Notification access is off. The phone app's home screen says **Notification access is off. Notifications are not mirrored to your PC.** | Tap **Fix** and switch it on |
| **Sync notifications** is off on the phone app's home screen | Switch it on |
| **Show phone notifications on this desktop** is off in the desktop's **Preferences** | Switch it on. The notifications still appear on the phone's **Overview** tab while it is off |
| The devices are not connected | See [Connection](#connection) |

### Notifications from one app are missing

| Cause | Fix |
|---|---|
| The app is switched off in the **Apps** list on the phone app's home screen | Switch it on |
| The app is blocked on the desktop | Open the phone's **Overview** tab, click **Notification settings…** and allow the app |
| The notification is a persistent one, such as a download, navigation or a running service | Switch on **Include ongoing notifications** in the phone app's **Settings** |

### Notifications stop arriving after a while

1. Work through
   [The connection drops when the phone's screen is off](#the-connection-drops-when-the-phones-screen-is-off).
2. Switch notification access for the app off and on again in the phone's
   settings. Android sometimes stops delivering notifications to an app
   after the app was updated.

### One-time codes are missing from notifications

On Android 15 and newer, Android hides one-time codes from apps with
notification access. Complete the
[companion device step](set-up-android-permissions.md#register-the-desktop-as-a-companion-device).
If your phone skips that step, the
[enhanced tier](set-up-enhanced-tier.md) has a grant for sensitive
notifications.

### A reply or an action does nothing

The notification must still be present on the phone, and the app that posted
it must still be installed. Some apps, such as banking apps and apps in a
work profile, post notifications without actions. The desktop then offers
only **Open on phone**.

## Other features

| Problem with | Guide |
|---|---|
| Messages, SMS and MMS | [Handle notifications and messages](notifications-and-messages.md) |
| File transfers and the gallery | [Transfer files and photos](transfer-files-and-photos.md) |
| Clipboard sync, also on Wayland | [Sync the clipboard](sync-clipboard.md) |
| Media keys, volume, Do not disturb | [Control media and the phone](control-media-and-phone.md) |
| Calls, Bluetooth pairing, call audio | [Make and receive calls](make-calls.md) |
| Wireless debugging, USB debugging, adb | [Set up the enhanced tier](set-up-enhanced-tier.md) |
| Phone screen, app windows, phone audio | [Mirror the screen and open phone apps](mirror-screen-and-apps.md) |
| Phone as webcam (next release, 0.5.0) | [Use the phone as a webcam](use-phone-as-webcam.md) |

The [frequently asked questions](../explanation/faq.md) answer what Tetheron
can and cannot do.
