# About privilege tiers and adb

Tether's features fall into two groups. Most of them work as soon as the
phone and the desktop are paired. A few need a one-time set-up with Android's
debugging tool, adb. This page explains where the line runs, why it is there,
and what you hand over when you cross it.

The steps are in [Set up the enhanced tier](../how-to/set-up-enhanced-tier.md).
The decisions are recorded in
[ADR-0007](../adr/0007-privilege-tiers.md),
[ADR-0016](../adr/0016-adb-integration.md) and
[ADR-0017](../adr/0017-shell-helper.md).

## Two tiers

The **normal tier** is everything the Tether app on the phone can do as an
ordinary app with the permissions you grant it on the phone: notifications
with actions and replies, messages, calls, the call log, contacts, photos,
file transfer, media controls, do not disturb, ringing the phone, battery and
signal, and the clipboard from the desktop to the phone.

The **enhanced tier** adds what an ordinary app is not allowed to do:

- show the whole screen and control it with mouse and keyboard, also with the
  phone's own screen off;
- open single apps on displays of their own, shown as windows on the desktop;
- capture the phone's audio and play it on the desktop;
- use the phone's camera as a webcam without a visible app on the phone
  (planned for 0.5.0);
- read the phone's clipboard in the background;
- switch on permissions for the Tether app that Android otherwise hides
  behind several settings screens, or does not offer to the user at all.

[Features and Phone Link parity](../reference/feature-parity.md) says for
every feature which tier it needs.

The enhanced tier is opportunistic. When the phone is reachable over adb, the
daemon uses it. When it is not, those features go quiet and the normal tier
carries on unchanged. Nothing in the normal tier depends on adb.

## What Android withholds from ordinary apps

Microsoft's Phone Link shows its best features only on phones whose maker
ships its companion app as a privileged system app. The reason is not
goodwill; the programming interfaces involved are closed to everyone else.

- **Displays for apps.** Creating a display that apps can be started on,
  with input, needs permissions that only system apps and holders of
  particular system roles get.
- **Screen capture.** An ordinary app can capture the screen through
  Android's screen-sharing dialog. The user must agree at every session, the
  app cannot inject touches or keys, cannot switch the screen off while
  capturing, and sees only the physical screen. That makes a viewer, not a
  remote control.
- **Input.** Injecting touches and keys into other apps needs a permission
  that ordinary apps cannot hold.
- **Clipboard.** Since Android 10, only the app in the foreground and the
  keyboard can read the clipboard.
- **Audio.** Capturing what the phone plays, without each app's cooperation,
  is reserved for the system.
- **Granting permissions.** Commands that grant a permission to an app
  without the user tapping through settings exist, but only the system and
  the debugging shell may run them.

These limits protect the user. An app that could read the screen, type and
grant itself permissions would be indistinguishable from spyware. Android
therefore gives such powers only to code that the phone's maker vouches for,
or to a developer who has physically enabled debugging on the phone.

## Why adb

That second door is the one Tether uses. Android's debugging bridge, adb,
gives a connected computer a command line on the phone that runs as a
special user called *shell*. The shell user may do most of what the list
above withholds: capture and create displays, inject input, read and write
the clipboard, capture audio, open the camera and run the commands that grant
permissions.

The open-source tool scrcpy has mirrored Android screens this way for years,
and its public source documents the many details that differ between Android
versions and phone makers. Since Android 11, adb also works over Wi-Fi
("Wireless debugging") after a pairing step, so a cable is not required.

The alternatives were considered and rejected:

| Alternative | Why not |
|---|---|
| Normal tier only | It leaves out the features people mean when they say "Phone Link". |
| Screen-sharing dialog (MediaProjection) | View only, consent at every session, no input, no screen-off, no app displays. |
| Accessibility service as remote control | Slow, cannot type efficiently, sits behind a restricted-settings warning, and resembles malware behaviour. |
| Root | Very few users have it, and on Samsung phones it trips Knox permanently. Tether never needs root and does not use it when it is there. |
| Shizuku | It is the same adb-shell model behind a second app maintained by someone else. Depending on it would make the set-up longer and add a party to trust. |
| Device owner mode | Needs a factory reset to provision. It is meant for company-managed phones. |
| A partnership with a phone maker | Not available to an open-source project. |

## The shell helper

Tether does not send a stream of shell commands to do its work. The daemon
uses adb to start one program on the phone, the **shell helper**, and then
talks to that program.

The helper is not a second download. It is a second entry point inside the
Tether app's own package. The daemon asks Android where the package is
installed and starts the helper from it with `app_process`, Android's
launcher for Java programs. The helper therefore always matches the version
of the installed app.

The helper and the app are nevertheless two separate processes with
different identities:

```text
  phone                                            desktop
 ┌──────────────────────────┐   Tether session   ┌──────────────┐
 │ Tether app (app user)    │◄──────────────────►│              │
 │  notifications, calls …  │   TLS, paired      │              │
 ├──────────────────────────┤                    │   tetherd    │
 │ shell helper (shell user)│◄──────────────────►│              │
 │  screen, input, audio …  │   adb tunnel,      │              │
 └──────────────────────────┘   one-time token   └──────────────┘
```

The helper runs as the shell user, not as the app. It cannot read the app's
private data, and the app cannot turn itself into the helper: only a
computer with adb access can start it. The helper has no part in pairing and
holds no long-lived identity.

When it starts, the helper tests each of its abilities against the Android
build it is running on and reports the list. The desktop hides whatever is
missing. Hidden parts of Android change between releases, sometimes in
monthly updates; probing means that a broken part costs one feature, not the
whole tier. If a feature fails later, the helper answers with an error and
keeps running.

The helper exits when its connection to the daemon closes. It does not
linger on the phone.

## The link between adb device and paired phone

adb and Tether each know the phone under a different name: adb by a serial,
Tether by the identity from pairing. Before the daemon starts a helper, it
makes sure the two are the same phone.

It sends a one-time token through adb to a receiver in the Tether app that
only the shell and the system may call. The app returns the token over the
encrypted Tether session. A token that comes back proves that this adb
device and this paired phone are one device. The daemon then stores the
phone's serial with the paired device.

## The private adb server

The daemon runs the ordinary `adb` program; it does not implement adb's
protocol itself. Developers also use adb, and they expect `adb devices` and
`adb kill-server` to concern only their own work. By default, Tether
therefore keeps its Wi-Fi connections apart: it runs a second adb server on
its own port with its own key in Tether's data directory. Your adb server
and key are not touched, and the phone does not appear in your tools because
of Tether.

USB is the exception. Only one adb server can own the USB connection, so a
phone on a cable is reached through your normal adb server and your key. The
daemon starts that server only when you set up a phone by cable or a phone
is already linked.

The setting `adb_server` switches everything to your own server; see
[Configuration and files](../reference/configuration.md).

## The one-time token

The helper connects back to the daemon through a tunnel that adb provides,
ending at a listener on the desktop that accepts local connections only.
Other programs on the desktop could connect to that listener too. Each
helper start therefore gets a fresh random token, and every connection the
helper opens must present it. A connection with a wrong token is closed.

The daemon passes the token to the helper on its standard input, not on its
command line, because command lines are visible to other processes on the
phone.

## What the helper can and cannot do

The helper does a fixed set of things on request of the daemon:

- capture a display, encode it and send the video;
- inject touches, keys, scrolling and text;
- create a display, start an app on it, resize it;
- start an app on the phone's own screen;
- switch the phone's screen panel off and on;
- watch and set the clipboard;
- capture audio;
- open a camera and send its video (planned for 0.5.0);
- apply and read back a fixed list of grants for the Tether app.

It does not run arbitrary commands for the desktop. The grants are a fixed
table of commands inside the helper; the daemon names an item, and the helper
runs the command that belongs to it. The list is in
[Android permissions and grants](../reference/android-permissions.md).

It also cannot do everything. Screens that an app marks as protected stay
black; there is no way around that from the shell. It cannot read other
apps' private data. It has no root rights.

## What this means for your security

The limits of the helper are limits of Tether's own code. They are not
limits of what you grant. **Authorising a computer for adb gives that
computer a full shell on the phone.** With it, any program running under
your account on the desktop that can use the authorised key could see the
screen, type, install apps and change settings on the phone, with or without
Tether.

That is why the set-up wizard says so before it begins, and why you should
set up the enhanced tier only on a computer you trust and keep to yourself.

Some points to weigh:

- The trust goes one way and is broad. Pairing lets the desktop use the
  features of the Tether app. adb authorisation lets it act as a developer on
  the phone.
- Developer options and debugging stay switched on for as long as you use
  the enhanced tier.
- The authorisation is revocable at any time on the phone: switch debugging
  off, or choose **Revoke USB debugging authorisations** in Developer
  options.
- If you do not want any of this, do not run the set-up. The normal tier
  never asks for adb.

[Security model](security-model.md) covers pairing, encryption and the trust
between the paired devices.

## What survives a restart

| After | What stays | What is lost |
|---|---|---|
| The helper exits or adb disconnects | The link, the authorisation, the grants | Open phone screen and app windows end. The daemon starts the helper again, waiting longer between attempts if it keeps failing. |
| The desktop or the daemon restarts | The link (stored in the configuration), the adb keys, the switches for phone audio and webcam | The helper, until the phone is connected and reachable again |
| The phone restarts | Pairing, the adb authorisation of the desktop, the grants applied to the Tether app | The helper. On Samsung phones, Wireless debugging is switched off. |

The last row is the awkward one. A Samsung phone that restarts stops
accepting adb over Wi-Fi until Wireless debugging is switched on again. One
of the grants lets the Tether app do that itself when the daemon asks, so
that the enhanced tier comes back without you opening Developer options.
One UI permits it only on Wi-Fi networks that you allowed for Wireless
debugging; elsewhere it switches the setting straight back off. A USB cable
is not affected.

## What has been verified

The enhanced tier has been tested on one phone, a Samsung Galaxy A55 with
One UI. On Android 16, all ten abilities of the helper in release 0.4
worked without a fallback; the camera was verified after the phone's update
to Android 17. Not yet verified: Samsung's Auto Blocker,
and the automatic return of Wireless debugging after a real restart of the
phone. Other phones may lack single abilities; the probing described above
is there to make that visible instead of fatal.
