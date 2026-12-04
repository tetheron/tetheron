# Frequently asked questions

Short answers, each with a link to the page that has the long one.

## About the project

### Is Tether affiliated with Microsoft?

No. Tether is an independent free-software project. Phone Link and Link to
Windows are trademarks of Microsoft, and Tether is not affiliated with or
endorsed by Microsoft. Tether reproduces behaviour that anyone can observe
and does not use, analyse or talk to Microsoft's software. See
[About the clean room, the licence and distribution](clean-room.md).

### Does Tether work with the Phone Link or Link to Windows apps?

No. Tether has its own protocol. You need Tether on the phone and Tether on
the desktop.

### Does it need an account or the internet?

Neither. There is nothing to sign in to. The phone and the desktop talk
directly over your local network and work with no internet connection. See
[About the security model](security-model.md).

### Is my data sent anywhere?

Only to the device you paired with. Tether has no server, no telemetry and no
push service. Data travels between the two devices over an encrypted
connection that only those two can open. Synced messages, contacts and
thumbnails are cached on the desktop, in your home directory. See
["What leaves your devices"](security-model.md#what-leaves-your-devices).

### Can I use it away from home?

Not by itself yet. Tether works on the local network. If both devices are on
a VPN or mesh network such as Tailscale or WireGuard, you can enter the
address by hand and it works across the internet. A relay that you can host
yourself is planned for Milestone 5. See
[About discovery and connectivity](connectivity.md) and
[Connect across networks](../how-to/connect-across-networks.md).

## Compatibility

### Does it work on my distribution?

The package supports Ubuntu 24.04 and newer, Linux Mint 22 and newer, and
Debian 13 and newer. On other distributions there is no package yet; you can
[build from source](../contributing/build-and-run.md). A Flatpak is planned
for Milestone 5. See [Supported platforms](../reference/supported-platforms.md)
and [About the clean room, the licence and distribution](clean-room.md).

### Does it work on Wayland?

Yes, with two differences from X11 that come from how Wayland and GNOME
work:

- A program on Wayland can read the clipboard only while it has focus, so
  text copied on the desktop is sent to the phone while the Tether app is
  focused. On X11 it is sent in the background.
- GNOME has no tray without an AppIndicator extension. Notifications work
  either way.

Most testing so far has been on Cinnamon with X11.
[Supported platforms](../reference/supported-platforms.md) has the details.

### Does it work with my phone brand?

Tether needs Android 14 or newer and no particular brand. Features that
Phone Link offers only on phones from partner manufacturers, such as screen
mirroring, work in Tether on any phone through the
[enhanced tier](privilege-tiers.md).

Two caveats. Most testing has been on one Samsung phone. And some
manufacturers stop background apps more aggressively than Android does;
Samsung and Xiaomi need one extra setting, which the app points you to. See
["Manufacturer app killers"](connectivity.md#manufacturer-app-killers).

The enhanced tier relies on Android internals that differ between versions
and manufacturers. The helper tests each ability when it starts, and the
desktop hides what does not work on your phone.

### Does it work with an iPhone?

No. There is no Tether app for iOS and none is planned. The
[roadmap](../roadmap.md) contains an experiment for Milestone 5 to find out
what the desktop could do with an iPhone over Bluetooth alone. Whether
anything ships depends on the result.

### Does it support RCS?

Not in the Messages tab. Android has no public interface that lets a
third-party app read or send RCS chats. RCS conversations still reach the
desktop as notifications, and you can reply to those. See
["Why Tether is not your SMS app"](clean-room.md#why-tether-is-not-your-sms-app).

## Installation and permissions

### Why is it not on Google Play?

Tether needs permissions that Play's policies do not allow for an app of its
kind: reading and sending SMS without being the default SMS app, the call
log, access to all files, and others. You install the APK from the
[releases page](https://github.com/Manas-salian/tether/releases). See
["Why Tether is not on Google Play"](clean-room.md#why-tether-is-not-on-google-play).

### Why does it need notification access?

Showing the phone's notifications on the desktop is only possible for an app
with notification access. It is the one Android mechanism for reading other
apps' notifications. Tether forwards them to your paired desktop and nowhere
else. You can exclude individual apps.

Android makes this permission awkward to grant for an app that was installed
from a file: you first have to choose **Allow restricted settings**. See
[Grant Android permissions](../how-to/set-up-android-permissions.md).

### Why does it ask for so many permissions?

Each feature needs the Android permission that guards its data: SMS
permissions for messages, contacts for names, phone permissions for calls,
media permissions for photos. The others keep the connection alive in the
background.

The permissions are independent. If you refuse one, the feature it belongs
to is switched off and the rest work: the phone tells the desktop which
features it can offer, and it offers a feature only while it holds the
permission. [Android permissions and grants](../reference/android-permissions.md)
lists every permission with its purpose.

### Why is adb needed for screen mirroring?

Android does not let an installed app do what mirroring with control needs:
inject touches and keys, turn the screen off while capturing, or create a
separate display for one app. On phones where Phone Link offers these, its
companion app is preinstalled by the manufacturer with system privileges.

The one route open to everyone else is Android's `shell` user, which is what
`adb` gives access to. Tether's desktop side starts a small helper on the
phone through adb, and the helper does the capturing and the input. See
[About privilege tiers and adb](privilege-tiers.md) and
[Set up the enhanced tier](../how-to/set-up-enhanced-tier.md).

Everything outside the enhanced tier works without adb.

### Do I need root?

No. Tether never requires root on the phone and does not use it if it is
there. On the desktop the daemon runs as your user. The one exception to
"never asks for a password" is the virtual camera for the webcam feature
(next release, 0.5.0), where loading a kernel module needs one prompt.

### Why does it use Bluetooth for calls?

For the sound only. Answering, declining and dialling go over the normal
Tether connection and work without Bluetooth. The audio of a mobile call,
however, is something Android routes itself, and the route it offers to
another device is the Bluetooth hands-free profile, the one car kits use. So
the desktop presents itself as a hands-free device. Phone Link does the
same. See [About calls and call audio](calls-and-audio.md).

## Tether and other projects

### How is Tether different from KDE Connect and GSConnect?

KDE Connect is a long-established project that links phones and desktops,
and GSConnect brings it to GNOME as a Shell extension. They overlap with
Tether in notifications, file transfer, clipboard and media control. If they
do what you need, there is no reason to switch.

What can be said from Tether's side:

- **Tether is not compatible with them.** It uses its own protocol and its
  own phone app. Adopting KDE Connect's protocol was considered and decided
  against; [ADR-0002](../adr/0002-wire-protocol.md) records why.
- **Scope.** Tether aims at the feature set of Phone Link. That includes
  call audio on the computer, SMS and MMS threads with history, and, through
  the enhanced tier, the phone's screen and apps in windows.
- **Pairing.** Tether makes you compare a six-digit code or scan a QR code,
  so that someone on the same network cannot place themselves between the
  devices at first contact. See [About the security model](security-model.md).
- **Desktop integration.** Tether is a daemon with a GTK app and a
  command-line tool, and it is not tied to one desktop environment.
- **Reach.** Tether is narrower: it supports only Android 14 and newer and
  only the Debian and Ubuntu family, and it is much younger and less tested.

Tether learned from KDE Connect and says so: its message formats were a
reference for which fields matter, and the background clipboard technique on
the phone is one KDE Connect also uses.

### How is Tether different from scrcpy?

scrcpy shows and controls an Android screen over adb. Tether's enhanced tier
works on the same principle, and its helper is an independent implementation
that follows techniques documented in and used by scrcpy; the source files
and the
[`NOTICE`](https://github.com/Manas-salian/tether/blob/main/NOTICE) file
credit it.

The difference is in what surrounds the mirror. In Tether, mirroring is one
feature next to notifications, messages, calls and files, in one app. The
desktop daemon sets up and maintains the adb connection for you, and phone
apps can be pinned to the desktop's menu. If you want only a mirror, scrcpy is the
more mature tool for it.

## Taking part

### Something does not work. What do I do?

Start with [Troubleshoot](../how-to/troubleshoot.md). If that does not help,
[report a bug](../how-to/report-a-bug.md). Report security problems
privately, as the
[security policy](https://github.com/Manas-salian/tether/blob/main/SECURITY.md)
describes.

### How do I help?

- Use Tether on your phone and desktop and report what you find. Phones and
  desktops other than the maintainer's are where reports help most.
- Pick an issue from the
  [issue tracker](https://github.com/Manas-salian/tether/issues) and say that
  you are working on it.
- Improve these pages; see
  [Write documentation](../contributing/writing-documentation.md).

[Contributing to Tether](../contributing/index.md) is the starting point, and
the [contributor tutorial](../contributing/first-build.md) gets you a running
build without a phone.
