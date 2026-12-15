# Grant Android permissions

The phone app asks for its permissions in a set-up wizard when you first open
it. This guide follows the wizard's order. Notifications need only the first
three steps: the status notification, notification access and battery
optimisation. Every later step switches on one more feature and can be
skipped. [Android permissions and grants](../reference/android-permissions.md)
lists every permission and what it is used for.

## Before you begin

- The app is installed on the phone: see
  [Install Tetheron on Android](install-android.md).
- Paths in the phone's settings use the wording of stock Android and of
  Samsung One UI. Other manufacturers use slightly different names.
- In Android's own lists the app is called **Tetheron** (**Tether** in 0.4.1
  and earlier).

## Allow the status notification

1. On **Welcome to Tetheron**, tap **Get started**.
2. On **Show a status notification**, tap **Allow notifications** and then
   **Allow** in the system dialog.
3. Tap **Continue**.

Android requires a visible notification while an app keeps a connection open
in the background. This one is silent and reads **Connected to** followed by
the name of your desktop.

## Allow notification access

Notification access lets the app read the phone's notifications and show them
on the desktop. Media controls need it as well.

1. On **Notification access**, tap **Open notification access settings**.
2. In the list that Android opens, tap **Tetheron** and switch on **Allow
   notification access**. Confirm the warning.
3. Return to the app. The screen says **Notification access is on.** Tap
   **Continue**.

![The notification access list in Android settings](../images/android/notification-access.svg)

### If the switch is greyed out: allow restricted settings

On Android 13 and newer, an app that did not come from an app store may be
refused notification access until you allow restricted settings for it.
Android then shows a **Restricted setting** message when you tap the switch.

1. Try to switch on notification access once, as described above. On some
   phones the menu entry of step 3 appears only after this attempt.
2. Open the phone's **Settings → Apps → Tetheron**. Long-pressing the app's
   icon and tapping **App info** leads to the same screen.
3. Tap the **⋮** menu in the top-right corner and choose **Allow restricted
   settings**. Confirm with your PIN or fingerprint.
4. Return to the app, tap **Open notification access settings** again and
   switch on notification access.

![The Allow restricted settings entry in the app info menu](../images/android/restricted-settings.svg)

If the **⋮** menu is missing, the restriction does not apply to your
installation and the switch already works.

## Turn off battery optimisation

Android pauses background apps when the screen is off. That delays
notifications and drops the connection.

1. On **Stay connected in the background**, tap **Allow unrestricted battery
   use**.
2. In the system dialog, tap **Allow**.
3. The screen says **Battery optimisation is off for Tetheron.** Tap
   **Continue**.

![The system dialog that asks to let the app run in the background](../images/android/battery-optimisation.svg)

If the dialog does not appear, or you declined it, open the phone's
**Settings → Apps → Tetheron → Battery** and choose **Unrestricted**.

## On Samsung: add the app to the never sleeping apps

One UI has its own mechanism that puts apps to sleep and ignores the setting
above. On a Samsung phone the wizard shows **One more step on Samsung** with
these instructions.

1. Open the phone's **Settings → Battery**. On some versions the path is
   **Settings → Battery and device care → Battery**.
2. Tap **Background usage limits**.
3. Open **Never sleeping apps** and tap **+**.
4. Select **Tetheron** and tap **Add**.
5. Check that the app is not listed under **Sleeping apps** or **Deep
   sleeping apps** on the same screen.
6. Return to the app and tap **Continue**.

![The Never sleeping apps list in Samsung settings](../images/android/never-sleeping-apps.svg)

A system update can move apps back to the sleeping list. If notifications
stop arriving after an update, check this list again.

## Allow messages and contacts

This step switches on the **Messages** tab of the desktop app and gives
callers and senders their names. Tap **Skip for now** to leave it off.

1. On **Messages and contacts**, tap **Allow messages and contacts**.
2. Allow each request that Android shows: SMS, contacts and phone.
3. The three lines **Messages (SMS/MMS)**, **Contacts** and **Phone state
   (SIM and signal)** show **Granted**. Tap **Continue**.

Your Messages app stays the default SMS app. Tetheron reads the conversations
and sends what you type on the desktop. It does not mark messages as read on
the phone and does not delete them.

## Allow photos and files

This step switches on the **Photos** tab of the desktop app. Sending and
receiving files needs no permission.

1. On **Photos and files**, tap **Allow photo and video access**.
2. In the system dialog, allow access to all photos and videos.
3. **Photos and videos** shows **Granted**. Tap **Continue**.

When you delete a photo from the desktop, the phone asks you to confirm. To
delete without the question, open **Settings → All files access** in the
phone app and switch it on. The
[enhanced tier](set-up-enhanced-tier.md) can apply the same grant from the
desktop.

## Allow calls

1. On **Calls**, tap **Allow calls**, or **Skip for now** to leave calls off.
2. Allow each request that Android shows: phone, call logs and nearby devices.
3. Tap **Continue**.

[Make and receive calls](make-calls.md) covers the Bluetooth set-up for call
audio.

## Register the desktop as a companion device

This step comes after [pairing](pair-devices.md). The wizard shows
**Register**, the name of your desktop and **as a companion**.

1. Tap **Register companion device**.
2. In the system dialog, tap **Allow**.
3. The screen says **Linked as a companion device.** Tap **Continue**.

With the registration, Android runs the app in the background more reliably.
On Android 15 and newer it also lets the app see one-time codes in
notifications, which Android otherwise hides.

Tap **Skip** to go on without it. The step is offered again each time you
pair.

### If the step says it is skipped

On some Android builds, including Android 16 with One UI 8.5, this
registration is reserved for system apps. The wizard says so and shows only
**Continue**. The one effect is that Android 15 and newer may hide one-time
codes from notifications on the desktop. The
[enhanced tier](set-up-enhanced-tier.md) has a grant for sensitive
notifications that lifts this.

## Grant a permission later

Open the phone app and tap the **Settings** icon in the top bar.

- **Features synced to your PC** has one switch per feature: **Messages**,
  **Contacts**, **Media controls**, **Photos**, **Accept files
  automatically**, **Clipboard**, **Calls**, **Call history** and **Bluetooth
  for calls**. A feature whose permission is missing says **Permission
  missing – tap to grant**. Tap the row and allow the request.
- **Special access** opens the system screens for **Do Not Disturb access**
  (needed to switch Do not disturb from the desktop), **Full-screen alerts**
  (needed so that find my phone shows over the lock screen), **All files
  access** and **Notification access**.

A change here reaches the desktop at the next connection. To apply it at
once, tap **Disconnect** and then **Connect** on the PC's card on the home
screen.

If notification access is lost, the home screen of the phone app shows
**Notification access is off. Notifications are not mirrored to your PC.**
Tap **Fix**.

## Grants that need adb

Android does not offer two things to normal apps: clipboard sync from the
phone while the app is in the background, and switching the audio of a call
from the desktop. They are granted once from the desktop over adb.
[Sync the clipboard](sync-clipboard.md) and
[Make and receive calls](make-calls.md) have the individual grants, and
[Set up the enhanced tier](set-up-enhanced-tier.md) applies all of them from
the desktop app.
