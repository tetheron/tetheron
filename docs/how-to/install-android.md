# Install Tether on Android

This guide installs the Tether app on the phone from a release file, checks
that the file is genuine, and covers updating and removing the app.

## Before you begin

- The phone must run Android 14 or newer.
- Tether is not on Google Play and will not be. You install it from an APK
  file. [Clean room, licence and distribution](../explanation/clean-room.md)
  gives the reasons.

## Install the APK from the releases page

1. On the phone, open the
   [releases page](https://github.com/Manas-salian/tether/releases) in a
   browser and download `tether-android-<version>.apk`. `<version>` is the
   release number, for example `0.4.1`.

2. Open the download. Android asks whether the browser may install unknown
   apps. Tap **Settings**, switch on **Allow from this source**, go back and
   tap **Install**.

3. If Play Protect shows a warning about an unknown app or offers to scan it,
   choose to install anyway.

4. If a Samsung phone blocks the installation, Auto Blocker is the likely
   cause. Switch it off under **Settings → Security and privacy → Auto
   Blocker**, install the app, then switch it on again.

   > [!NOTE]
   > Auto Blocker also blocks adb. Leave it off if you use the
   > [enhanced tier](set-up-enhanced-tier.md).

5. Open Tether. The set-up wizard starts; continue with
   [Grant Android permissions](set-up-android-permissions.md).

## Install from an F-Droid repository

This is not available yet. The project has decided to run its own F-Droid
repository, so that the F-Droid client can update Tether automatically
([ADR-0008](../adr/0008-distribution.md)), but no repository address has been
published. The [roadmap](../roadmap.md) tracks it. Until then, the releases
page is the only source.

## Verify the download

Release APKs are signed with the project key. The SHA-256 fingerprint of the
signing certificate is:

```text
dd87db65274499ba7aab364bce0bf70662dca61de6e2119ba4f97b56288c57cf
```

To check a download, copy the APK to the desktop, or download it there as
well.

1. Compare the checksum of the file with the `SHA256SUMS` file attached to
   the same release:

   ```sh
   sha256sum tether-android-<version>.apk
   ```

   The printed value must equal the one in `SHA256SUMS`. This shows that the
   download is complete and is the file that was published.

2. Check who signed it. `apksigner` is part of the Android SDK build tools:

   ```sh
   apksigner verify --print-certs tether-android-<version>.apk
   ```

   The line `Signer #1 certificate SHA-256 digest` must show the fingerprint
   above. This shows that the file was signed with the project key.

> [!WARNING]
> If the fingerprint differs, do not install the file.

## Update

1. Download the newer `tether-android-<version>.apk` from the releases page.
2. Open it and tap **Update**.

Android keeps the pairing, the permissions and the settings. Grants that were
made over adb also survive an update. The app starts its background service
again after the update when **Run on boot** is on in the app's **Settings**
(the default).

Update the desktop package to the same release: see
[Install Tether on Linux](install-desktop.md).

## Switch between a debug build and a release build

A debug build is one you built from source; see
[Build, run and install from source](../contributing/build-and-run.md). It has
the same package name as a release, `org.tether.android`, but a different
signing key. Android refuses to install one over the other.

1. On the desktop, unpair the phone: see
   [Pair and unpair devices](pair-devices.md).
2. Uninstall the build that is on the phone.
3. Install the other build.
4. Run the set-up wizard and pair again.

Uninstalling deletes the phone's identity, so the desktop sees the new
installation as a new phone. Permissions and adb grants must be given again.

## Find the installed version

Open the phone app, tap the **Settings** icon and scroll to the bottom. The
last line reads **Tether**, the version, **protocol v1** and the licence.

## Uninstall

1. Unpair first, so that the desktop forgets the phone: on the phone app's
   home screen, tap **Unpair** on the card of each PC.
2. Uninstall Tether like any other app, for example from **Settings → Apps →
   Tether → Uninstall**.

Android removes the app's identity, its settings and its permissions. Grants
made over adb are removed too. Files that Tether received stay in
`Download/Tether` on the phone.

If you turned on Developer options or Wireless debugging for the enhanced
tier, they stay on. Switch them off in the phone's settings if you no longer
need them.
