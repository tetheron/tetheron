# About Tether

Tether connects an Android phone to a Linux desktop over your own network. It
is a clean-room Phone Link for Linux: it aims to offer what Microsoft Phone
Link offers on Windows, built from publicly visible behaviour and not from
Microsoft's software. You read and answer notifications and text messages on
the desktop, take calls through the computer's speakers and microphone, move
files and photos both ways, and, after a one-time set-up over `adb`, show and
control the phone's screen in a window.

Tether is two products that work together. **Tether for Android** is an app
you install on the phone. **Tether for Linux** is one package with a
background daemon (`tetherd`), a desktop app (`tether`) and a command-line tool
(`tether-cli`). The two sides find each other on the local network, pair once,
and from then on talk over an encrypted connection that only those two devices
can open. There is no account and no server in between.

![The Tether desktop app showing the Overview tab of a connected phone](images/desktop/overview.png)

## What Tether can do

The current release is 0.4.1.

- **Notifications**: phone notifications appear as desktop notifications, with
  their action buttons, inline reply and dismissal in both directions.
- **Messages**: SMS and MMS threads with full history, search, and sending
  from the desktop, including dual SIM.
- **Calls**: answer, decline, dial and hang up from the desktop, with a call
  log. Call audio runs through the computer over Bluetooth.
- **Photos and files**: a gallery of the phone's photos, and file transfer in
  both directions.
- **Clipboard**: text copied on one device can be pasted on the other.
- **Media and phone controls**: a media player for the phone that the
  desktop's media keys control, phone volume, Do Not Disturb, find my phone,
  battery and signal.
- **Phone screen, app windows and phone audio**: the phone's screen in a
  window with mouse and keyboard, phone apps in windows of their own, and the
  phone's sound on the computer. These need the
  [enhanced tier](explanation/privilege-tiers.md).
- **Phone as webcam**: the phone's camera as a virtual camera for call apps.
  This is built and ships with the next release, 0.5.0.

[Features and Phone Link parity](reference/feature-parity.md) lists every
feature, what it needs and how far it has been verified.

## What you need

- A desktop running a Debian or Ubuntu family distribution: Ubuntu 24.04 or
  newer, Linux Mint 22 or newer, or Debian 13 or newer. See
  [Supported platforms](reference/supported-platforms.md).
- A phone running Android 14 or newer.
- Both devices on the same network. A VPN or mesh network also works when you
  enter the address by hand; see
  [About discovery and connectivity](explanation/connectivity.md).

Calls with audio on the computer also need Bluetooth on both devices. The
enhanced tier needs USB debugging or Wireless debugging on the phone.

Both downloads are on the
[releases page](https://github.com/Manas-salian/tether/releases).

## Principles and status

- **No account, no cloud.** Nothing is sent to a server. The devices
  authenticate each other with keys they generate themselves; see
  [About the security model](explanation/security-model.md).
- **Clean room.** Tether reproduces behaviour that anyone can observe. It does
  not reverse-engineer or interoperate with Microsoft software. Tether is not
  affiliated with or endorsed by Microsoft.
- **Free software.** Everything is licensed GPL-3.0-or-later.
- **Not on Google Play.** The Android app is installed from a file
  (sideloaded), because it needs permissions that Play's policies do not
  allow for an app of this kind.

[About the clean room, the licence and distribution](explanation/clean-room.md)
gives the reasons behind the last three.

Tether is under active development and has not reached version 1.0. It has
one maintainer, and most testing so far has been on a Samsung phone and Linux
Mint with Cinnamon on X11, so other phones and desktops are less well
covered. A self-hosted relay for use
away from home, a Flatpak package and a mount of the phone's storage in the
file manager are planned. The [roadmap](roadmap.md) has the plan and the
[changelog](reference/changelog.md) has what each release changed.

## Where to go next

This documentation is in four parts, sorted by what you need at the moment you
open it.

| Part | What it is for |
|---|---|
| [Tutorials](tutorials/index.md) | Lessons that lead you through one exercise from start to a working result. |
| [How-to guides](how-to/index.md) | Steps for one goal, for when you already know what you want to do. |
| [Reference](reference/index.md) | Complete, neutral descriptions of commands, files, permissions, interfaces and the protocol. |
| [Explanation](explanation/index.md) | Background: why Tether works the way it does and what was traded off. |

Pick your starting point:

- **You are new to Tether.** Follow
  [Connect your phone for the first time](tutorials/first-connection.md).
- **You have a task.** Open the [how-to guides](how-to/index.md). If something
  does not work, start with [Troubleshoot](how-to/troubleshoot.md).
- **You are looking something up.** The [reference](reference/index.md) has
  the [command-line tools](reference/cli.md), the
  [configuration and files](reference/configuration.md) and the
  [Android permissions and grants](reference/android-permissions.md).
- **You want to understand Tether.** Start with
  [About the architecture](explanation/architecture.md) or the
  [frequently asked questions](explanation/faq.md).
- **You want to contribute.** Read
  [Contributing to Tether](contributing/index.md), then build and run Tether
  without a phone in the
  [contributor tutorial](contributing/first-build.md).

Found a bug or missing a feature? See [Report a bug](how-to/report-a-bug.md)
or go to the
[issue tracker](https://github.com/Manas-salian/tether/issues). Report
security problems privately, as the
[security policy](https://github.com/Manas-salian/tether/blob/main/SECURITY.md)
describes.
