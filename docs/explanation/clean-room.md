# About the clean room, the licence and distribution

Some of Tether's rules are not about code. This page explains four of them:
how Tether relates to the Microsoft product it resembles, the licence it is
released under, how it reaches users, and one product decision about text
messages that follows from the same thinking.

## What "clean room" means here

Tether sets out to do on Linux what Microsoft Phone Link and its Android
companion, Link to Windows, do on Windows. It reproduces their publicly
observable behaviour: what the product shows, what a user can do with it and
what its public documentation says.

Tether does not reverse-engineer, decompile or interoperate with Microsoft
software or protocols. In practice that means three things.

- **The implementation is Tether's own.** The wire protocol, the pairing
  scheme and both apps were designed for Tether; the
  [architecture decision records](../adr/README.md) show where each design
  came from. Where Tether ends up using the same Android mechanism as Link to
  Windows, such as a foreground service or Bluetooth hands-free for call
  audio, it is because that is the mechanism Android offers for the job.
- **Tether does not talk to Microsoft's apps.** You cannot pair Tether on
  Linux with Link to Windows on a phone, or the Tether phone app with Phone
  Link on Windows. Both ends must be Tether.
- **Contributors are bound by the same rule.** A contributor must not
  decompile, disassemble, capture the traffic of or otherwise analyse the
  Phone Link or Link to Windows programs, and must not contribute knowledge
  that was obtained that way. Public documentation, screenshots and behaviour
  that any user can see are fine.

The rule is a statement about every line in the repository, so it holds
only as long as every contribution respects it. That is why it is the first
ground rule in the [contributing guide](../contributing/index.md).

### Open-source work that Tether does build on

The clean-room rule is about Microsoft's proprietary software. It does not
forbid learning from open-source projects, and Tether credits the ones it
learned from.

- **scrcpy** (Apache-2.0). The shell helper that powers the enhanced tier is
  an independent implementation that follows techniques documented in and
  used by scrcpy. The files that follow a scrcpy technique say so in their
  header, and the repository's
  [`NOTICE`](https://github.com/Manas-salian/tether/blob/main/NOTICE) file
  carries the attribution.
- **KDE Connect**. Its plugin payloads served as a reference for which
  fields matter in notifications, messages and similar features. No code was
  copied. The background clipboard technique on the phone is one that KDE
  Connect also uses.
- **gst-plugin-gtk4** (MPL-2.0) is linked into the desktop app.

Open-source code may be reused only under a licence compatible with
GPL-3.0, and must be credited.

## Trademarks and affiliation

Phone Link and Link to Windows are trademarks of Microsoft. Tether is not
affiliated with or endorsed by Microsoft. The project uses those names only
to say what Tether is comparable to, as on the
[feature parity](../reference/feature-parity.md) page. The product itself has
its own name and its own logo.

## Why GPL-3.0-or-later

Everything in the repository is licensed GPL-3.0-or-later: the Android app,
the desktop programs, the protocol schemas, the build scripts and this
documentation.

[ADR-0009](../adr/0009-licence.md) gives the reasoning. The property the
project cares about most is that the link between your phone and your
computer stays under your control. A permissive licence such as MIT or
Apache-2.0 would let a phone manufacturer or a cloud company ship a closed
version with the same features and a proprietary relay in the middle, which
is the outcome the project exists to avoid. A copyleft licence requires such
a version to stay open.

Among the copyleft licences, version 3 was chosen for compatibility.
Tether needs to be able to include Apache-2.0 code, and Apache-2.0 code can
be combined into a GPL-3.0 work but not into a GPL-2.0-only one. "Or later"
avoids being stuck if a future version of the GPL is needed.

Other options were considered:

- **MPL-2.0** applies copyleft per file and allows a proprietary combination
  at the level of the finished program, which defeats the purpose.
- **AGPL-3.0** for everything was judged unnecessary for programs that run on
  your own devices. It will be considered separately for the relay server,
  which is a network service; that will be a decision record of its own.

The costs are accepted: components under GPL-incompatible licences cannot be
linked, and some companies do not contribute to or embed GPL-3.0 software.

## Why a sign-off and no contributor agreement

Contributions are accepted under the
[Developer Certificate of Origin](https://developercertificate.org/) (DCO).
You add a `Signed-off-by` line to each commit, which certifies that you have
the right to submit the work under the project's licence. There is no
contributor licence agreement (CLA) to sign.

A CLA would let the project relicense contributions later. The decision
record rejects it for that reason: it deters contributors and concentrates
power in the maintainer. With the DCO, nobody, the maintainer included, can
move Tether to a licence other than a later GPL version without the consent
of every contributor. The project accepts that.

[Submit a pull request](../contributing/pull-requests.md) shows how to sign
off.

## Why Tether is not on Google Play

Tether for Android is installed from an APK file, and it will not be
published on Google Play. [ADR-0008](../adr/0008-distribution.md) gives the
reason: Tether needs permissions and behaviours that Play's policies forbid
or put behind a review for an app that is not the phone's default handler.

- Reading and sending SMS and reading the call log, without being the
  default SMS or phone app.
- Access to all files, for deleting photos from the desktop.
- The list of all installed apps, for notification icons and the app list.
- The exemption from battery optimisation.
- A second entry point that is designed to be run as Android's `shell` user.

Phone Link's own companion app has such access as a manufacturer or partner
exception. An independent open-source project does not. Play would also
require a developer account and signing through Play. The decision record
calls installing from a file the only honest route.

Not being on Play has costs for you:

- You must allow your browser or file manager to install apps.
- On Android 13 and later you must choose **Allow restricted settings**
  before you can grant notification access. See
  [About discovery and connectivity](connectivity.md).
- Play does not update the app for you.

And one for the project: it holds the key that signs the APK. Android accepts
an update only if it is signed with the same key, so losing the key would
mean a new app identity. The fingerprint of the signing certificate is
published so that you can check a download.

The decision record also names an F-Droid repository run by the project as
the update channel, since the F-Droid client can install updates from a
third-party repository automatically. Publishing that repository is planned
for Milestone 6. Until then, release APKs are on the
[releases page](https://github.com/Manas-salian/tether/releases). Inclusion
in F-Droid's main repository is welcome later; it is not a condition for a
release, because its lead time is days to weeks.

The Android app contains no Google Play Services and no Firebase, and the
project's rules forbid adding them. That is consistent with the no-cloud
rule: Tether does not use Google's push service to wake the phone.

[Install Tether on Android](../how-to/install-android.md) has the steps.

## Why a `.deb` first and Flatpak later

Tether for Linux ships as one Debian package that contains the daemon, the
app and the command-line tool. It supports Ubuntu 24.04 and newer, its
derivatives such as Linux Mint 22, and Debian 13 and newer.

The package format was chosen for what it can install. The decision record
describes a `.deb` as the only format that can ship all of these without the
user configuring anything:

- a systemd user unit, so that the daemon starts at login;
- a D-Bus activation file, so that opening the app starts the daemon;
- a firewall profile for `ufw`;
- dependencies on the distribution's own `avahi-daemon` and `adb`.

Flatpak is the right long-term format for the desktop app, and it is planned
for Milestone 5. It was not chosen first because the daemon fits poorly in a
sandbox: it has to own a name on the session bus, talk to Avahi and BlueZ,
start `adb`, and be started by systemd. Doing that well is a piece of work of
its own.

Snap and AppImage were rejected. Neither can install the unit and D-Bus
files, and Snap is disabled by default on Linux Mint. A Launchpad PPA was
deferred because it requires building from source on Launchpad, which means
maintaining a vendored copy of every Rust dependency.

The cost is that only the Debian and Ubuntu family is supported today. On
other distributions you have to
[build from source](../contributing/build-and-run.md) until the Flatpak
exists. An apt repository, so that updates arrive with the system's, is
planned for Milestone 6; until then the package is on the
[releases page](https://github.com/Manas-salian/tether/releases).

[Install Tether on Linux](../how-to/install-desktop.md) has the steps.

## Why Tether is not your SMS app

Tether shows your text messages on the desktop and sends new ones, but it
does not become the phone's default SMS app. Your phone keeps using Google
Messages or Samsung Messages. This follows the same line as the rest of this
page: Tether adds to the phone and replaces nothing.

Android allows any app with the SMS permissions to read messages and to send
them. Only the default SMS app may change what is stored: mark a message as
read, delete it, save a draft.

Becoming the default app would mean replacing your messaging app with
Tether's, which would need a complete messaging interface on the phone. You
would also lose RCS chats, because RCS has no public interface for
third-party apps. [ADR-0011](../adr/0011-sms-non-default-app.md) rejects
that.

The consequences are visible in the product:

- Reading a message on the desktop does not mark it as read on the phone.
  The desktop keeps its own read state.
- You cannot delete messages on the phone from the desktop.
- RCS chats are not in the Messages tab. They still reach the desktop as
  notifications that you can reply to.

Phone Link works the same way and has the same limits on most phones.

[Handle notifications and messages](../how-to/notifications-and-messages.md)
describes how this looks in use.
