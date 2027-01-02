# How-to guides

Each guide lists the steps that reach one goal. If you have never used
Tetheron, start with the tutorial
[Connect your phone for the first time](../tutorials/first-connection.md).

## Set up

- [Install Tetheron on Linux](install-desktop.md): install, update or remove
  the `.deb` or the tarball, open the firewall, start the daemon.
- [Install the AppImage](install-appimage.md): run Tetheron from one file
  without root rights, set it up for your user, update or remove it.
- [Install Tetheron on Android](install-android.md): install the phone app
  with adb or from the phone's browser, verify, update or remove it.
- [Grant Android permissions](set-up-android-permissions.md): give the phone
  app the access each feature needs and keep Android from putting it to sleep.
- [Pair and unpair devices](pair-devices.md): pair by QR code or six-digit
  code, disconnect, unpair.
- [Connect across networks](connect-across-networks.md): reach the phone by
  address, or over a VPN or mesh network.

## Everyday features

- [Handle notifications and messages](notifications-and-messages.md): answer
  and dismiss notifications, choose which apps appear, read and send SMS and
  MMS.
- [Transfer files and photos](transfer-files-and-photos.md): send files in
  both directions and browse the phone's gallery.
- [Sync the clipboard](sync-clipboard.md): copy on one device and paste on
  the other.
- [Control media and the phone](control-media-and-phone.md): use media keys,
  change the volume, switch Do not disturb, ring a lost phone.
- [Make and receive calls](make-calls.md): answer, decline and dial from the
  desktop, and talk through the desktop over Bluetooth.

## Enhanced tier

These features need a one-time developer connection (adb) between the desktop
and the phone. [Privilege tiers and adb](../explanation/privilege-tiers.md)
explains what that connection allows.

- [Set up the enhanced tier](set-up-enhanced-tier.md): connect the desktop to
  the phone's USB debugging or Wireless debugging.
- [Mirror the screen and open phone apps](mirror-screen-and-apps.md): show
  and control the phone's screen, open phone apps in their own windows, play
  the phone's audio.
- [Use the phone as a webcam](use-phone-as-webcam.md): use the phone's camera
  in call apps on the desktop.

## Command line and problems

- [Script Tetheron from the command line](use-the-command-line.md): drive every
  feature with `tether-cli`.
- [Check for updates](check-for-updates.md): how Tetheron learns about a new
  release, and how to switch that off.
- [Troubleshoot](troubleshoot.md): find the cause of a problem from its
  symptom and fix it.
- [Report a bug](report-a-bug.md): collect versions and logs, remove personal
  data, file an issue.
