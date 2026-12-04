# Glossary

The terms this documentation uses, in alphabetical order. Each entry links
to the page that covers the subject.

## Ability

A function of the shell helper that passed its check on a particular phone,
for example `mirror.main`, `display.new` or `camera`. The desktop hides a
feature whose ability is missing. Compare *capability*. See
[Wire protocol](protocol.md).

## adb

Android Debug Bridge, the command-line tool of the Android platform tools.
The enhanced tier uses it to start the shell helper on the phone. See
[Privilege tiers and adb](../explanation/privilege-tiers.md).

## ADR

Architecture decision record: a short document that records one decision
that is expensive to reverse, with its context and consequences. See
[Architecture decisions](../adr/README.md).

## App

The Tether app on either side: the Tether app for Android on the phone, or
the GTK app `tether` on the desktop. The documentation says which one is
meant.

## App-op

A per-app switch of Android that allows or denies one operation, set with
`appops set` over adb. Several grants are app-ops. See
[Android permissions and grants](android-permissions.md).

## Beacon

A small UDP broadcast on port 7360 with which the desktop and the phone
announce themselves on the local network. It complements mDNS. See
[Discovery and connectivity](../explanation/connectivity.md).

## Capability

A feature name that a device announces when a connection starts, for example
`messages`, `calls` or `enhance`. A feature is used only when both sides
announce its capability. See [Wire protocol](protocol.md).

## Clean room

The way Tether is built: it reproduces behaviour of Microsoft Phone Link
that anyone can observe, without using Microsoft's code or protocols. See
[Clean room, licence and distribution](../explanation/clean-room.md).

## Companion device

A device that Android has registered as belonging to an app, through the
CompanionDeviceManager. Tether registers the paired desktop where the
Android build allows it. See
[Android permissions and grants](android-permissions.md).

## Daemon

`tetherd`, the background program on the desktop. It holds the connection
to the phone and offers its functions on D-Bus to the app and to
`tether-cli`. See [Architecture](../explanation/architecture.md).

## D-Bus

The message bus of the Linux desktop. The daemon owns the name
`org.tether.Daemon` on the session bus. See [D-Bus API](dbus-api.md).

## Desktop

The Linux computer that runs `tetherd`. The Android app calls it "PC". See
[Supported platforms](supported-platforms.md).

## Device id

The identifier of a desktop or a phone: the SHA-256 hash of the public key
in its certificate, written as 64 lowercase hexadecimal characters.
`tether-cli` accepts a unique prefix. See
[Security model](../explanation/security-model.md).

## Enhanced tier

The features that need the privileges of the adb shell on the phone: screen
mirroring, app windows, phone audio, webcam and grants. It is set up once
per phone and desktop. Compare *normal tier*. See
[Privilege tiers and adb](../explanation/privilege-tiers.md).

## Grant

A permission or special access that the desktop gives to the Tether app for
Android over adb, for example `manage_ongoing_calls`. See
[Android permissions and grants](android-permissions.md).

## HFP

Hands-Free Profile, the Bluetooth profile of car kits and headsets. The
desktop takes the hands-free role so that the phone plays call audio
through it. See [Calls and call audio](../explanation/calls-and-audio.md).

## Hold

The state after a deliberate disconnect. Neither side reconnects until the
user chooses **Connect** on one of them. See
[Pair and unpair devices](../how-to/pair-devices.md).

## Manual address

A host name or IP address of the other device, entered by hand when
discovery does not find it. See
[Connect across networks](../how-to/connect-across-networks.md).

## mDNS

Multicast DNS, the discovery mechanism of the local network (Avahi on
Linux). Tether announces the service type `_tether._tcp`. See
[Discovery and connectivity](../explanation/connectivity.md).

## Mirror

A window on the desktop that shows the phone's screen, or one phone app, and
sends mouse and keyboard input back. See
[Mirror the screen and open phone apps](../how-to/mirror-screen-and-apps.md).

## MPRIS

Media Player Remote Interfacing Specification, the D-Bus interface that
Linux desktops use to show and control media players. The daemon offers one
MPRIS player per phone and pauses desktop players during calls. See
[Control media and the phone](../how-to/control-media-and-phone.md).

## Normal tier

The features that work with the Tether app for Android alone, with
permissions granted on the phone: notifications, messages, contacts, photos,
files, clipboard, media and calls. Compare *enhanced tier*. See
[Privilege tiers and adb](../explanation/privilege-tiers.md).

## Notification access

The Android special access that lets an app read the notifications of other
apps. See [Android permissions and grants](android-permissions.md).

## Pair

To make a phone and a desktop trust each other. Both sides compare a short
code, or the phone scans a QR code from the desktop; after that each side
stores the other's certificate. See
[Pair and unpair devices](../how-to/pair-devices.md).

## Phone

The Android device that runs the Tether app for Android. See
[Supported platforms](supported-platforms.md).

## Pinning (app)

Adding a launcher for one phone app to the desktop's application menu with
**Pin to desktop**. See
[Mirror the screen and open phone apps](../how-to/mirror-screen-and-apps.md).

## Pinning (certificate)

Storing the certificate of the other device at pairing and accepting only
that certificate on later connections. No certificate authority is
involved. See [Security model](../explanation/security-model.md).

## Private adb server

An adb server that the daemon runs on its own port (5038) with its own key,
separate from an adb server you may use yourself. See
[Configuration and files](configuration.md).

## SAS

Short authentication string: the six-digit code that both devices show
during pairing. Equal codes prove that no third party sits between the
devices. See [Security model](../explanation/security-model.md).

## SCO

The Bluetooth link that carries the voice of a call between the phone and a
hands-free device. The phone opens it; the desktop can only close it. See
[Calls and call audio](../explanation/calls-and-audio.md).

## Secondary stream

An additional TLS connection between the same two paired devices for bulk
data (files, photos, attachments), so that large transfers do not delay the
main connection. See [Wire protocol](protocol.md).

## Shell helper

A small program from the Tether app for Android that the desktop starts over
adb. It runs with the privileges of the adb shell and performs the work of
the enhanced tier. It stops when the adb connection ends. See
[Privilege tiers and adb](../explanation/privilege-tiers.md).

## Sideload

To install an Android app from an APK file instead of an app store. See
[Install Tether on Android](../how-to/install-android.md).

## Tether

The project and its three parts: the Tether app for Android, the daemon
`tetherd` and the desktop app `tether`, with the command-line client
`tether-cli`. See [Architecture](../explanation/architecture.md).

## Tray

The area of the desktop panel that shows status icons. The desktop app shows
the phone's battery and a menu there. See
[Supported platforms](supported-platforms.md).

## v4l2loopback

A Linux kernel module that creates virtual camera devices. Tether feeds the
phone's camera into such a device, labelled `Tether Phone Camera`. See
[Use the phone as a webcam](../how-to/use-phone-as-webcam.md).

## Virtual camera

The `v4l2loopback` device that call apps and browsers list as a camera
while the phone is used as a webcam. See
[Use the phone as a webcam](../how-to/use-phone-as-webcam.md).

## Virtual display

An additional display that exists only in the phone's memory. Each phone
app opened in its own window runs on one. See
[Screen mirroring, app windows and webcam](../explanation/screen-mirroring.md).

## Wireless debugging

The Android developer option that lets adb connect over Wi-Fi instead of
USB. See [Set up the enhanced tier](../how-to/set-up-enhanced-tier.md).
