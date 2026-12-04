# Connect your phone for the first time

In this tutorial we install Tether on a Linux desktop and on an Android phone,
pair the two with a QR code, and answer a phone notification from the desktop.
It takes about fifteen minutes.

We take one path through the set-up: the `.deb` package on the desktop, the
APK on the phone, the smallest set of permissions, and pairing by QR code. The
[how-to guides](../how-to/index.md) cover the other options.

## What you need

- A desktop running Ubuntu 24.04, Linux Mint 22 or Debian 13, or a newer
  version of one of them, on a 64-bit Intel or AMD processor.
- A phone running Android 14 or newer.
- Both devices on the same Wi-Fi or wired network. A guest Wi-Fi network does
  not work, because it keeps devices apart.
- A password that lets you run `sudo` on the desktop.

## 1. Install Tether on the desktop

1. On the desktop, open the
   [releases page](https://github.com/Manas-salian/tether/releases) in a
   browser. Under the latest release, download the file whose name starts with
   `tether_` and ends with `_amd64.deb`. The browser saves it to `~/Downloads`.

2. Open a terminal and install the package:

   ```sh
   cd ~/Downloads
   sudo apt install ./tether_*_amd64.deb
   ```

   `apt` lists the packages it adds and asks you to confirm. Near the end of
   its output you see two lines that start with `tether:`.

3. Start the daemon, the background service that talks to the phone:

   ```sh
   systemctl --user daemon-reload
   systemctl --user enable --now tetherd.service
   ```

   The commands print nothing when they succeed.

4. Allow Tether through the firewall:

   ```sh
   sudo ufw allow Tether
   sudo ufw allow mdns
   ```

   Each command answers with `Rules updated` or `Rule added`. If the terminal
   says `ufw: command not found`, your desktop has no `ufw` firewall and there
   is nothing to allow: go on.

5. Open **Tether** from the applications menu.

   The window shows **No devices yet** and a **Show pairing QR…** button. Leave
   the window open; we come back to it in step 4.

## 2. Install Tether on the phone

Tether is not on Google Play. We install it from a file, which Android calls
installing an unknown app.

1. On the phone, open the
   [releases page](https://github.com/Manas-salian/tether/releases) in the
   browser and download `tether-android-<version>.apk` from the same release.

2. Open the downloaded file. Android says that the browser is not allowed to
   install unknown apps. Tap **Settings**, switch on **Allow from this
   source**, go back and tap **Install**.

3. If Play Protect asks about an unknown app, choose to install it anyway.

4. Tap **Open**.

   Tether shows **Welcome to Tether**.

   ![The Welcome to Tether screen of the phone app](../images/android/wizard-welcome.svg)

## 3. Grant the permissions

The phone app starts with a set-up wizard. We grant the three permissions that
notifications need and skip the rest. You can grant the others later; see
[Grant Android permissions](../how-to/set-up-android-permissions.md).

1. Tap **Get started**.

2. On **Show a status notification**, tap **Allow notifications**, then
   **Allow** in the system dialog.

   The screen says **Granted.** Tap **Continue**.

3. On **Notification access**, tap **Open notification access settings**.

   Android opens its list of apps with notification access. Tap **Tether** and
   try to switch it on. Android refuses and shows a **Restricted setting**
   message, because the app did not come from an app store. That is expected.

   ![The notification access list in Android settings](../images/android/notification-access.svg)

4. Lift the restriction:

   1. Open the phone's **Settings → Apps → Tether**.
   2. Tap the **⋮** menu in the top-right corner.
   3. Choose **Allow restricted settings** and confirm with your PIN or
      fingerprint.

   ![The Allow restricted settings entry in the app info menu](../images/android/restricted-settings.svg)

5. Go back to the Tether app and tap **Open notification access settings**
   again. Tap **Tether**, switch it on and confirm the warning.

   Back in Tether, the screen says **Notification access is on.** Tap
   **Continue**.

6. On **Stay connected in the background**, tap **Allow unrestricted battery
   use**, then **Allow** in the system dialog.

   The screen says **Battery optimisation is off for Tether.** Tap
   **Continue**.

7. On a Samsung phone, the wizard now shows **One more step on Samsung**.
   Follow the four lines on the screen: open the phone's **Settings →
   Battery → Background usage limits → Never sleeping apps**, tap **+**,
   select **Tether** and tap **Add**. Return to Tether and tap **Continue**.
   Other phones do not show this screen.

8. On **Messages and contacts**, tap **Skip for now**. Do the same on **Photos
   and files** and on **Calls**.

   The wizard shows **Find your PC**, with a **Scan QR** button.

## 4. Pair by QR code

1. On the desktop, in the Tether window, click **Show pairing QR…**.

   A **Pair by QR** dialog opens with a QR code. Below it, the dialog says
   **Valid for 5 minutes. Keep this window open while scanning.**

   ![The Pair by QR dialog on the desktop](../images/desktop/pairing-qr.png)

2. On the phone, tap **Scan QR**. Allow Tether to use the camera when Android
   asks, and point the camera at the code on the desktop's screen.

   ![The phone scanning the pairing QR code](../images/android/pairing-qr-scan.svg)

   The phone shows **Paired with** followed by the name of your desktop. The
   desktop shows the same message with the phone's name, and the phone appears
   in the sidebar of the Tether window.

3. On the phone, tap **Continue**.

4. On **Register … as a companion**, tap **Register companion device** and
   tap **Allow** in the system dialog. On some phones the screen says that the
   step is skipped and offers only **Continue**; tap that instead.

5. On **You're all set**, tap **Open Tether**.

   The phone shows its home screen. Under **Paired PCs**, the card for your
   desktop says **Connected**. A silent **Connected to** notification stays in
   the phone's notification shade for as long as the link is up.

   ![The phone app's home screen with a connected PC](../images/android/home-connected.svg)

6. On the desktop, click the phone in the sidebar.

   The **Overview** tab shows the phone's battery level and, further down, a
   **Notifications** group.

   ![The Overview tab of a connected phone](../images/desktop/overview.png)

## 5. See a notification arrive

1. Make an app on the phone post a notification that you can answer. The most
   reliable way is to ask someone to send you a message in a chat app, or to
   send one to yourself from another device.

2. Watch the desktop.

   Within about a second, a desktop notification pops up with the sender and
   the text. The same notification appears as a row in the **Notifications**
   group on the **Overview** tab.

## 6. Reply to it, then dismiss it

1. In the **Notifications** group, type a short answer into the reply field
   of the row and click the **Send reply** button next to it.

   The window shows **Reply sent**. On the phone, the chat app sends your
   answer as if you had typed it into the notification there.

2. Click the **Dismiss on phone** button of the row.

   The row disappears from the desktop, and the notification disappears from
   the phone's notification shade.

Tether is now running on both devices. The phone reconnects by itself when it
comes back to the network, after a restart of either device, and when you log
in to the desktop.

## Where to go next

- [Mirror your phone screen](mirror-your-phone.md): the second tutorial.
- [Grant Android permissions](../how-to/set-up-android-permissions.md): switch
  on the features we skipped (messages, contacts, photos, calls).
- [Install Tether on Linux](../how-to/install-desktop.md): the tray icon and
  starting Tether at login.
- [Handle notifications and messages](../how-to/notifications-and-messages.md):
  choose which apps appear on the desktop.
- [Security model](../explanation/security-model.md): what pairing protects
  you from, and why no account is involved.
