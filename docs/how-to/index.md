# How-to guides

A how-to guide lists the steps that reach one goal. The guides assume that you
know what you want to do. If you have never used Tether, start with the
tutorial [Connect your phone for the first time](../tutorials/first-connection.md).

## Set up

| Guide | Goal |
|---|---|
| [Install Tether on Linux](install-desktop.md) | Install, update or remove the `.deb`, open the firewall, start the daemon, get the tray icon |
| [Install Tether on Android](install-android.md) | Install, verify, update or remove the phone app |
| [Grant Android permissions](set-up-android-permissions.md) | Give the phone app the access each feature needs, and keep Android from putting it to sleep |
| [Pair and unpair devices](pair-devices.md) | Pair by QR code, by six-digit code or from the command line; disconnect; unpair |
| [Connect across networks](connect-across-networks.md) | Reach the phone by address, or over a VPN or mesh network |

## Everyday features

| Guide | Goal |
|---|---|
| [Handle notifications and messages](notifications-and-messages.md) | Answer and dismiss notifications, choose which apps appear, read and send SMS and MMS |
| [Transfer files and photos](transfer-files-and-photos.md) | Send files in both directions and browse the phone's gallery |
| [Sync the clipboard](sync-clipboard.md) | Copy on one device and paste on the other |
| [Control media and the phone](control-media-and-phone.md) | Use media keys, change the volume, switch Do not disturb, ring a lost phone |
| [Make and receive calls](make-calls.md) | Answer, decline and dial from the desktop, and talk through the desktop over Bluetooth |
| [Script Tether from the command line](use-the-command-line.md) | Drive every feature with `tether-cli` |

## Enhanced tier

These features need a one-time developer connection (adb) between the desktop
and the phone. [Privilege tiers and adb](../explanation/privilege-tiers.md)
explains what that connection allows.

| Guide | Goal |
|---|---|
| [Set up the enhanced tier](set-up-enhanced-tier.md) | Connect the desktop to the phone's Wireless debugging or USB debugging |
| [Mirror the screen and open phone apps](mirror-screen-and-apps.md) | Show and control the phone's screen, open phone apps in their own windows, play the phone's audio |
| [Use the phone as a webcam](use-phone-as-webcam.md) | Use the phone's camera in call apps on the desktop (ships with the next release, 0.5.0) |

## When things go wrong

| Guide | Goal |
|---|---|
| [Troubleshoot](troubleshoot.md) | Find the cause of a problem from its symptom and fix it |
| [Report a bug](report-a-bug.md) | Collect versions and logs, remove personal data, and file an issue |
