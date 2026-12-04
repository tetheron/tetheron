# About Tetheron

Tetheron connects an Android phone to a Linux desktop over your own network.
There is no account and no cloud service: the two devices pair once and then
talk to each other directly over an encrypted connection. Tetheron is free
software, licensed GPL-3.0-or-later.

![The Tetheron desktop app showing the Overview tab of a connected phone](images/desktop/overview.png)

## What it does

With the phone paired, the desktop gets:

- the phone's notifications, with their action buttons and inline reply
- SMS and MMS conversations, with history, search and sending
- calls: answer, decline and dial, with the call audio on the computer over
  Bluetooth
- file transfer in both directions and a gallery of the phone's photos
- a shared clipboard
- media controls, phone volume, Do Not Disturb, find my phone, battery and
  signal

After a one-time set-up over adb, the
[enhanced tier](explanation/privilege-tiers.md) adds the phone's screen in a
window with mouse and keyboard, phone apps in windows of their own, and the
phone's audio on the desktop. The phone's camera as a webcam comes with the
next release, 0.5.0.

The current release is 0.4.1. The
[feature list](reference/feature-parity.md) says what each feature needs.

## What you need

- A desktop running Ubuntu 24.04 or newer, Linux Mint 22 or newer, or Debian
  13 or newer. From release 0.5.0 there is also a tarball with an install
  script for Fedora, Arch Linux and other distributions. See
  [Supported platforms](reference/supported-platforms.md).
- A phone running Android 14 or newer.
- Both devices on the same network, or on the same VPN.
- Bluetooth on both devices, if you want call audio on the computer.
- USB debugging or Wireless debugging on the phone, for the enhanced tier.

The Android app and the Debian package are on the
[releases page](https://github.com/tetheron/tetheron/releases). The programs
in the package are still named `tether` (the desktop app), `tetherd` (the
daemon) and `tether-cli`. They keep those names until a later release.

## Where to go

| If you want to | Read |
|---|---|
| get a phone connected for the first time | [Tutorials](tutorials/index.md), starting with [Connect your phone for the first time](tutorials/first-connection.md) |
| do one particular thing, or fix a problem | [How-to guides](how-to/index.md) and [Troubleshoot](how-to/troubleshoot.md) |
| look up a command, a file or a permission | [Reference](reference/index.md) |
| know why Tetheron works the way it does | [Explanation](explanation/index.md) |

Bugs and feature requests go to the
[issue tracker](https://github.com/tetheron/tetheron/issues), questions to
the [discussions](https://github.com/tetheron/tetheron/discussions). The
[roadmap](roadmap.md) shows what is planned, and
[Contributing](contributing/index.md) is the place to start if you want to
help.
