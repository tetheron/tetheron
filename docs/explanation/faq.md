# Frequently asked questions

## About the project

### Does it need an account or the internet?

Neither. The phone and the desktop talk directly over your local network,
and that works with no internet connection. With one, Tetheron asks GitHub
once a day whether a newer release exists, which you can
[switch off](../how-to/check-for-updates.md). See
[About the security model](security-model.md).

### Is my data sent anywhere?

Only to the device you paired with. Tetheron has no server, no telemetry and
no push service. The daily update check sends the version of Tetheron to
GitHub and none of your data. Synced messages, contacts and thumbnails are cached on the
desktop, in your home directory. See
["What leaves your devices"](security-model.md#what-leaves-your-devices).

### Can I use it away from home?

Yes, if both devices are on a VPN or mesh network such as Tailscale or
WireGuard: enter the other device's address by hand, as
[Connect across networks](../how-to/connect-across-networks.md) describes.
Without a VPN, Tetheron works on the local network only. A relay that you
can host yourself is planned.

### Why are the commands called tether?

The project used to be called Tether and was renamed Tetheron. The programs
(`tether`, `tetherd`, `tether-cli`) and identifiers such as file paths and
D-Bus names still carry the old name. They will follow in a later release.

### Is it affiliated with Microsoft?

No. Tetheron is an independent project with its own protocol, and it does
not work with Microsoft's Phone Link or Link to Windows apps.

## Compatibility

### Does it work on my distribution?

There is a package for Ubuntu 24.04 and newer, Linux Mint 22 and newer, and
Debian 13 and newer. There is also a tarball with an install
script for other distributions that have GTK 4.14 and libadwaita 1.5, such
as Fedora 40 and newer and Arch Linux. Elsewhere you can
[build from source](../contributing/build-and-run.md) until the planned
Flatpak exists. See [Supported platforms](../reference/supported-platforms.md).

### Does it work on Wayland?

Yes, with two differences from X11. A program on Wayland can read the
clipboard only while it has focus, so text you copy on the desktop is sent
to the phone while the Tetheron window is focused, where on X11 it is sent
in the background. And GNOME shows the tray icon only with an AppIndicator
extension. [Supported platforms](../reference/supported-platforms.md) has
the details.

### Does it work with my phone brand?

Any phone with Android 14 or newer should work. Samsung and Xiaomi stop
background apps more aggressively than Android does and need one extra
setting, which the app points you to; see
["Manufacturer app killers"](connectivity.md#manufacturer-app-killers). The
[enhanced tier](privilege-tiers.md) relies on Android internals that differ
between versions and manufacturers, so the desktop hides any part of it that
does not work on your phone.

### Does it work with an iPhone?

No. There is no Tetheron app for iOS and none is planned.

### Does it support RCS?

Not in the Messages tab, because Android has no public interface that lets a
third-party app read or send RCS chats. RCS conversations still reach the
desktop as notifications, and you can reply to those. See
["Why Tetheron is not your SMS app"](licence-and-distribution.md#why-tetheron-is-not-your-sms-app).

## Installation and permissions

### Why is it not on Google Play?

The app needs permissions that Play's policies do not allow for an app of
its kind, among them reading and sending SMS without being the default SMS
app, the call log and access to all files. You install the APK from the
[releases page](https://github.com/tetheron/tetheron/releases). See
["Why Tetheron is not on Google Play"](licence-and-distribution.md#why-tetheron-is-not-on-google-play).

### Why does it ask for so many permissions?

Each feature needs the Android permission that guards its data: notification
access for notifications, SMS permissions for messages, contacts for names,
phone permissions for calls, media permissions for photos. The rest keep the
connection alive in the background. If you refuse a permission, only the
feature it belongs to is switched off.
[Android permissions and grants](../reference/android-permissions.md) lists
every permission with its purpose.

### Why is adb needed for screen mirroring?

Android does not let an installed app inject touches and keys, turn the
screen off while capturing, or create a separate display for one app.
Android's `shell` user may do all of that, and adb is how a computer reaches
it. The daemon starts a small helper on the phone through adb, and the
helper does the capturing and the input. Everything outside the enhanced
tier works without adb. See
[About privilege tiers and adb](privilege-tiers.md).

### Do I need root?

No. Tetheron never requires root on the phone and does not use it if it is
there. On the desktop the daemon runs as your user. The one password prompt
is for the virtual camera of the webcam feature,
because loading a kernel module needs administrator rights.

### Why does it use Bluetooth for calls?

For the sound only. Answering, declining and dialling go over the normal
connection and work without Bluetooth. Android routes the audio of a mobile
call itself, and the route it offers to another device is the Bluetooth
hands-free profile that car kits use, so the desktop presents itself as a
hands-free device. See [About calls and call audio](calls-and-audio.md).

## Other projects

### How is it different from KDE Connect and GSConnect?

KDE Connect, and GSConnect for GNOME, overlap with Tetheron in
notifications, file transfer, clipboard and media control. If they do what
you need, there is no reason to switch. Tetheron adds call audio on the
computer, SMS and MMS conversations with history, and the phone's screen and
apps in windows, and it makes you compare a six-digit code or scan a QR code
when you pair. It is younger and less tested, supports fewer systems, and
is not compatible with KDE Connect:
[ADR-0002](../adr/0002-wire-protocol.md) records why it has its own
protocol.

### How is it different from scrcpy?

scrcpy shows and controls an Android screen over adb, and Tetheron's
enhanced tier follows techniques that scrcpy documents and uses. In
Tetheron, mirroring sits next to notifications, messages, calls and files in
one app, the daemon keeps the adb connection up for you, and phone apps can
be pinned to the desktop's menu. If you want only a mirror, scrcpy is the
more mature tool.

## Taking part

### Something does not work. What do I do?

Start with [Troubleshoot](../how-to/troubleshoot.md). If that does not help,
[report a bug](../how-to/report-a-bug.md). Report security problems
privately, as the
[security policy](https://github.com/tetheron/tetheron/blob/main/SECURITY.md)
describes.

### How do I help?

Use Tetheron and report what you find. Reports from phones and desktops
other than the maintainer's Samsung phone and Linux Mint help most. To work
on the code or these pages, start at
[Contributing](../contributing/index.md).
