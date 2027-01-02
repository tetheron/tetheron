# Check for updates

Tetheron asks GitHub once a day whether a newer release exists and tells you
when there is one. It does not download or install anything by itself.

This is the only request Tetheron makes to the internet. It goes to
`api.github.com`, carries the version of Tetheron and nothing about you, your
phone or your desktop, and you can switch it off.

## On the desktop

The daemon does the check: the first one ten minutes after it started, then
once in 24 hours.

When a newer release exists:

- the app shows a banner **Tetheron** *version* **is available** with a
  button **Release notes**, which opens the release page;
- you get one desktop notification for that version;
- `tether-cli self` shows it on the line `update check`.

To look now, open **Preferences** and click the button on the **Check now**
row, or run:

```sh
tether-cli update
```

Then install the new version the way you installed Tetheron: see "Update" in
[Install the desktop package](install-desktop.md#update) or
[Install the AppImage](install-appimage.md#update).

If the connected phone's app is older than the latest release, the device's
`AppUpdateAvailable` property is true (see the
[D-Bus reference](../reference/dbus-api.md)).

## On the phone

The app does the same check while its background service runs and the phone
has an internet connection. When a newer release exists, **Settings** shows a
row **Tetheron** *version* **is available** and you get one notification.
Tapping either opens the release page. **Check now** in **Settings** looks at
once.

Install the new APK as described in
[Install the Android app](install-android.md#update).

## Switch it off

- Desktop: **Preferences**, **Check for updates**, or
  `tether-cli config update-check false`.
- Phone: **Settings**, **Check for updates**.

Switched off, no request is made and no update is shown. Each side has its
own switch.
