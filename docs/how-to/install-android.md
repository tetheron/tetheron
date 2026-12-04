# Install Tetheron on Android

The phone app is an APK file published on the
[releases page](https://github.com/tetheron/tetheron/releases). Tetheron is
not on Google Play. You install the file either from the desktop with adb or
from the phone's browser.

The phone must run Android 14 or newer.

## Install with adb from the desktop (recommended)

The desktop package already depends on `adb`, nothing has to be downloaded or
allowed in the phone's browser, and the USB debugging set-up is the same one
the [enhanced tier](set-up-enhanced-tier.md) needs later for screen
mirroring.

You need a USB data cable and the
[desktop package installed](install-desktop.md). The menu names below are
Samsung's. Other phones name them slightly differently.

1. On the phone, open **Settings → About phone → Software information**. Tap
   **Build number** seven times and enter the phone's PIN. **Developer
   options** now appears in Settings.

2. Open **Settings → Developer options** and switch **USB debugging** on.

3. Connect the phone to the desktop with the cable and unlock it.

4. On the desktop, download `tether-android-<version>.apk` from the
   [releases page](https://github.com/tetheron/tetheron/releases).
   `<version>` is the release number, for example `0.5.0`.

5. In a terminal, check that adb sees the phone:

   ```sh
   adb devices
   ```

   The first time, the phone asks whether to allow USB debugging. Tick
   **Always allow from this computer** and allow it. Run the command again.
   The phone's line must end in `device`.

6. Install the app:

   ```sh
   adb install tether-android-<version>.apk
   ```

   The command prints `Success`. If Play Protect shows a warning about an
   unknown app or offers to scan it, choose to install anyway.

7. Open **Tetheron** on the phone (**Tether** in 0.4.1 and earlier). The
   set-up wizard starts. Continue with
   [Grant Android permissions](set-up-android-permissions.md). Android may
   still ask you to allow restricted settings before it grants notification
   access. That guide has the steps.

Once the app is installed and paired, the enhanced tier can also reach the
phone without a cable. [Set up the enhanced tier](set-up-enhanced-tier.md)
covers Wireless debugging.

On a Samsung phone, Auto Blocker blocks adb and can block installing an APK.
If a step is refused, switch it off under **Settings → Security and privacy →
Auto Blocker**. Leave it off if you use the enhanced tier.

## Install from the phone's browser

1. On the phone, open the
   [releases page](https://github.com/tetheron/tetheron/releases) in a
   browser and download `tether-android-<version>.apk`.

2. Open the download. Android asks whether the browser may install unknown
   apps. Tap **Settings**, switch on **Allow from this source**, go back and
   tap **Install**.

3. If Play Protect shows a warning about an unknown app or offers to scan it,
   choose to install anyway.

4. Open the app and continue with
   [Grant Android permissions](set-up-android-permissions.md).

## Verify the download

Release APKs are signed with the project key. The SHA-256 fingerprint of the
signing certificate is:

```text
dd87db65274499ba7aab364bce0bf70662dca61de6e2119ba4f97b56288c57cf
```

Check the file on the desktop. If you downloaded it on the phone, copy it
over or download it again.

1. Compare the checksum of the file with the `SHA256SUMS` file attached to
   the same release:

   ```sh
   sha256sum tether-android-<version>.apk
   ```

   The printed value must equal the one in `SHA256SUMS`.

2. Check who signed it. `apksigner` is part of the Android SDK build tools:

   ```sh
   apksigner verify --print-certs tether-android-<version>.apk
   ```

   The line `Signer #1 certificate SHA-256 digest` must show the fingerprint
   above. If it differs, do not install the file.

## Update

Download the newer APK on the desktop, connect the phone and run:

```sh
adb install -r tether-android-<version>.apk
```

Without adb, download the newer APK on the phone, open it and tap **Update**.

Either way Android keeps the pairing, the permissions, the settings and the
grants that were made over adb. The app starts its background service again
after the update when **Run on boot** is on in the app's **Settings** (the
default).

Update the [desktop package](install-desktop.md#update) to the same release.

## Switch between a debug build and a release build

A debug build is one you
[built from source](../contributing/build-and-run.md). It has the same
package name as a release, `org.tether.android`, and a different signing key,
so Android refuses to install one over the other.

1. On the desktop, [unpair the phone](pair-devices.md#unpair).
2. Uninstall the build that is on the phone.
3. Install the other build.
4. Run the set-up wizard and pair again.

Uninstalling deletes the phone's identity, so the desktop sees the new
installation as a new phone. Permissions and adb grants must be given again.

## Find the installed version

Open the phone app, tap the **Settings** icon and scroll to the bottom. The
last line shows the version, **protocol v1** and the licence.

## Uninstall

1. Unpair first, so that the desktop forgets the phone: on the phone app's
   home screen, tap **Unpair** on the card of each PC.
2. Uninstall the app like any other, for example from **Settings → Apps →
   Tetheron → Uninstall**.

Android removes the app's identity, its settings, its permissions and the
grants made over adb. Files that the app received stay in `Download/Tether`
on the phone.

Developer options, USB debugging and Wireless debugging stay on. Switch them
off in the phone's settings if you no longer need them.
