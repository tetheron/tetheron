# Tether for Android: install and set-up guide

This guide walks through installing Tether on an Android 14+ phone, granting the
permissions it needs to run in the background and mirror notifications, and
pairing it with a Linux desktop running the `tether` package. Samsung One UI
steps are called out where they differ; Xiaomi/HyperOS notes will follow when
that device is tested.

Tether is **not on Google Play** and never will be
([ADR-0008](adr/0008-distribution.md)). You install it as an APK ("sideload") or
through Tether's own F-Droid repository.

## 1. Install the app

### Option A: APK from GitHub Releases

1. On the phone, open the latest release page in a browser and download
   `tether-android-<version>.apk`.
2. Open the download. Android asks whether the browser may install unknown apps:
   tap **Settings**, enable **Allow from this source**, go back and tap
   **Install**.
3. If Play Protect shows "Unknown app blocked" or a scan prompt, choose
   **Install anyway** (Tether is open source; verify the APK as described below if
   you want to be sure).

To verify the download, compare the SHA-256 shown on the release page with the
file (`sha256sum` on the PC after copying it over), or check the signing
certificate fingerprint printed in the release notes with
`apksigner verify --print-certs tether-android-<version>.apk`.

### Option B: Tether's F-Droid repository (automatic updates)

1. Install the F-Droid client (from f-droid.org).
2. In F-Droid: **Settings → Repositories → +**, and scan the QR code or enter the
   repository URL from the project README. The fingerprint shown must match the
   one in the README.
3. Search for **Tether** and install. Updates arrive like any other F-Droid app.

## 2. First launch: the set-up wizard

The wizard runs once and can be reopened from **Settings → Set-up checks** in the
app. Each step shows a green tick when it is satisfied, so you can leave and come
back.

### 2.1 Allow notifications

Android 13+ asks whether Tether may post notifications. Tap **Allow**. Tether uses
this for its single persistent "Connected to <PC>" notification (which keeps the
background service alive) and for a warning when something needs attention. The
channel is low priority and silent.

### 2.2 Notification access (the important one)

Tether reads your notifications on the phone so it can show them on the PC. This
is the **Notification access** special permission, granted in system settings.

1. Tap **Open notification access** in the wizard. You land on
   *Settings → Notifications → Device & app notifications* (Samsung:
   *Settings → Notifications → Advanced settings → Notification access*).
2. Tap **Tether**, then **Allow notification access**, and confirm the system
   warning.

**If the toggle is greyed out or you see "Restricted setting"** (this happens for
every sideloaded app on Android 13 and newer):

1. Go back to the phone's **Settings → Apps → Tether** (Samsung: *Settings → Apps →
   Tether*).
2. Tap the **three-dot menu** in the top-right corner and choose **Allow
   restricted settings**. On some Android 14 builds the menu item only appears
   *after* you have tried to turn on the toggle once, so do step 2.2 first, then
   come back here.
3. Confirm, then return to the notification access screen; the toggle is now
   enabled.

If the three-dot menu is missing entirely, the APK was installed by an app that
Android treats as a "session installer" and the restriction does not apply; the
toggle should already work.

### 2.3 Battery optimisation

Android puts background apps to sleep ("Doze"), which would delay notifications
for minutes and drop the connection. The wizard shows the system dialog **"Let app
always run in background?"**: tap **Allow**.

If the dialog does not appear or you declined it: **Settings → Apps → Tether →
Battery → Unrestricted** (Samsung: *Settings → Apps → Tether → Battery →
Unrestricted*).

### 2.4 Samsung only: never sleeping apps

One UI has its own app sleeper that ignores the Android setting above.

1. **Settings → Battery → Background usage limits**.
2. Open **Never sleeping apps**, tap **+**, select **Tether**, tap **Add**.
3. While there, make sure Tether is *not* listed under **Sleeping apps** or
   **Deep sleeping apps**.
4. Optional: turn off **Put unused apps to sleep** if you are happy with the
   battery trade-off; otherwise step 2 is sufficient.

The wizard deep-links to this screen on Samsung devices.

### 2.5 Messages and contacts (optional)

Allow **SMS**, **Phone** and **Contacts** when asked. Tether uses them to show
your message threads on the PC, send texts and MMS from the PC, and resolve
contact names and photos. Your Messages app stays the default; Tether never
marks messages read or deletes them on the phone. Tap **Skip** to leave
messaging off; you can grant it later in **Settings**.

### 2.6 Photos and files (optional)

Allow **Photos and videos** so the PC can browse your gallery, and optionally
**All files access** so photos deleted from the PC go without a confirmation
prompt on the phone. Received files are saved to `Download/Tether`. Skip to
leave the gallery off.

### 2.7 Find your PC and pair

Make sure the PC has the `tether` package installed and the daemon is running
(`systemctl --user status tetherd`), and that the phone and PC are on the **same
Wi-Fi network**. The wizard shows nearby PCs within a few seconds. Choose one of:

**Scan QR (fastest).** On the PC open the Tether app and choose **Pair a phone →
Show QR** (or run `tether-cli qr` in a terminal). Tap **Scan QR** on the phone and
point the camera at the code. The QR carries the PC's address and a one-time
secret, so pairing completes without any further confirmation. The code is valid
for five minutes.

**Pick from the list (compare a code).** Tap the PC in the list. Both the phone
and the PC now show the same **six-digit code**. Check that the digits match, then
tap **Confirm** on the phone and **Confirm** on the PC. If the digits differ,
tap **Reject** on both: something on your network is interfering (see
troubleshooting). Either side can start this; the PC can also tap *Pair* on a
phone it sees.

**Enter an address manually.** If the PC does not appear, tap **Add PC by
address** and type the PC's IP (and port if changed from 7360), for example
`192.168.1.20`. The PC's addresses are shown in its Tether app under *Pair a
phone → Manual*, or with `ip -4 addr` in a terminal. Then pair with the code as
above.

### 2.8 Companion device dialog

Right after pairing, Android shows a system dialog like **"Tether wants to connect
to <PC name>"** (Samsung words it "Allow Tether to access <PC name>?"). Tap
**Allow**.

This registers the PC as a *companion device* with Android. It is what lets
Tether keep running in the background reliably and, on Android 15 and newer, what
allows one-time passcodes (2FA codes) in notifications to be shown on the PC
instead of being hidden. If you decline, Tether still works but you may miss
OTP notifications and the connection may be killed more often; you can redo it
from **Settings → Set-up checks → Companion device**.

### 2.9 Done

The main screen shows the PC card (connected, paired, battery sent), a
notification-sync toggle, and a per-app list where you can exclude apps from
syncing. Notifications from the phone should now appear on the PC within a
second, and the PC's Messages, Photos and Files tabs fill in over the first
minute. **Settings** has per-feature switches (messages, contacts, media,
photos, auto-accept files, clipboard) and shortcuts to the system permissions.

### 2.10 Optional: adb grants for clipboard, silent delete and call audio switching

Android does not let normal apps read the clipboard in the background or delete
other apps' photos without asking. With USB debugging enabled and the phone
connected to the PC, these one-time commands unlock both:

```sh
adb shell pm grant org.tether.android android.permission.READ_LOGS
adb shell appops set org.tether.android SYSTEM_ALERT_WINDOW allow
adb shell appops set org.tether.android MANAGE_EXTERNAL_STORAGE allow
```

For calls, one more grant lets the desktop switch a call's audio between this
PC, the phone and the phone's loudspeaker (without it only "back to the phone"
works from the desktop):

```sh
adb shell appops set org.tether.android MANAGE_ONGOING_CALLS allow
```

After that, anything you copy on the phone appears in the PC clipboard within
about a second (Android may show a brief "Tether pasted from your clipboard"
message), and photo deletes from the PC need no confirmation. The grants survive
app updates but not an uninstall. Without them, copy on the phone and use the
**Send clipboard** Quick Settings tile or share text to **Send to PC**.

## 3. Day-to-day behaviour

- The persistent **"Connected to <PC>"** notification is required by Android for
  background services. You can silence it by long-pressing it and turning the
  channel's importance to minimum; Android then shows a generic "app is running"
  summary instead.
- Tether reconnects automatically after Wi-Fi changes, phone reboots (it starts
  on boot) and PC restarts. Reconnection can take up to a minute after a long
  outage because of exponential back-off.
- **Disconnect** on either side stays disconnected: neither device redials until
  you press **Connect** on one of them (or restart the app/daemon).
- Unpair from either side (**phone: PC card → Unpair**; **PC: device page →
  Unpair** or `tether-cli unpair <id>`). Both sides forget each other.
- **Clipboard** syncs both ways automatically (phone → PC needs the grants in
  2.10). **Files**: share anything to **Send to PC**, or drag files onto the
  phone's page in the PC app; incoming files go to `Download/Tether`.
- **Calls**: grant the phone and call-log permissions in Tether's Settings on
  the phone. Incoming
  calls show a banner on the PC with Answer and Decline; the Calls tab has the
  dialer and the call log. To talk through the PC, turn Bluetooth on on both
  devices and use **Set up call audio** on the PC's Calls tab once (confirm the
  same 6-digit code on both). During a call the in-call window switches the
  audio between **This PC**, **Phone** and **Speaker** (needs the adb grant in
  2.10; without it only **Phone** works from the PC, and you can pick the PC
  on the phone's own call screen under Bluetooth).
- **Phone screen, apps and phone audio** (enhanced tier): on the PC open the
  phone's page and start **Set up** under *Phone screen*. On the phone,
  enable Developer options (Settings → About phone → Software information →
  tap *Build number* seven times), open Developer options → **Wireless
  debugging**, switch it on, choose *Pair device with QR code* and scan the
  code the PC shows. Afterwards the PC can show and control the phone's
  screen, open phone apps in their own windows (Apps tab) and play the
  phone's audio. This gives that PC a full debugging shell on the phone:
  set it up only on a computer you trust. Wireless debugging switches off
  when the phone restarts; choose *Always allow on this network* when the
  phone asks, so Tether can switch it back on.
- **Find my phone**: the PC's Ring button plays an alarm at full volume even in
  silent mode until you tap Stop or 60 seconds pass.

## 4. Troubleshooting

**The phone does not see the PC (and vice versa).**

- Same network? Both devices must be on the same Wi-Fi/LAN segment. A phone on
  mobile data or on the router's 5 GHz "guest" network will not find the PC.
- **Guest network / AP isolation.** Many routers isolate wireless clients from
  each other ("AP isolation", "client isolation", "guest Wi-Fi"). Turn it off
  for your main network or put both devices on a wired/trusted segment.
- **Firewall on the PC.** If `ufw` is active, allow Tether's port:
  `sudo ufw allow Tether` (the package installs an application profile for
  7360/tcp and 7360/udp). Also make sure mDNS is allowed: `sudo ufw allow mdns`
  or `sudo ufw allow 5353/udp`. Other firewalls: open TCP and UDP 7360 inbound.
- **mDNS blocked.** Some routers and mesh systems drop multicast. Tether also
  broadcasts a UDP beacon, but if both fail, use **Add PC by address** with the
  PC's IP. Pairing and everything after it works identically over a manual
  address. Giving the PC a fixed IP/DHCP reservation keeps this reliable.
- **VPN on the phone.** A VPN (including some ad-blockers that use the VPN API)
  routes traffic away from the LAN. Exclude Tether from the VPN or disable it
  while pairing. Private DNS does not matter.
- **Avahi on the PC.** `systemctl status avahi-daemon` should be active;
  `avahi-browse -rt _tether._tcp` should list the PC itself and, when the phone
  app is open, the phone.

**The six-digit codes do not match.** Reject on both sides and try again, ideally
with the QR method. Persistently different codes mean another device on the
network is answering as your PC; do not confirm.

**Notifications stop arriving after a while.**

- Check the wizard's **Set-up checks**: notification access, battery
  unrestricted, Samsung never-sleeping, companion device. Samsung periodically
  resets apps to "sleeping" after an OS update; re-add Tether.
- Turn notification access **off and on again** for Tether in system settings.
  Android sometimes unbinds the listener after an app update.
- Make sure the phone has not enabled a Wi-Fi power-saving mode that disconnects
  from Wi-Fi when the screen is off (Samsung: *Settings → Connections → Wi-Fi →
  Advanced*; keep Wi-Fi on during sleep).

**OTP/2FA codes are missing from notifications on Android 15.** Complete the
companion device step (2.8). Without the association, Android redacts
one-time-code notifications for all third-party listeners.

**Notification actions or replies do nothing.** The originating app must still
be installed and the notification still present on the phone. Some apps (banking,
work profiles) mark their notifications as non-actionable; Tether then shows only
"Open on phone".

**"Install blocked" on Samsung with Auto Blocker.** Auto Blocker (One UI 6+) may
block sideloading from some sources. Temporarily disable it under *Settings →
Security and privacy → Auto Blocker*, install, then re-enable it. (Auto Blocker
also blocks adb, which only matters for the Enhanced tier in a later milestone.)

**Collecting logs.** Phone: **Settings → Export logs** in the app. PC:
`journalctl --user -u tetherd -f` or `tether-cli log`. Please attach both to bug
reports and remove anything personal.

## 5. Uninstalling

Unpair from the PC first (so the PC forgets the phone), then uninstall the app as
usual. Android removes the companion association with the app. To remove all of
Tether's data from the PC: `tether-cli unpair <id>` for each phone, then delete
`~/.local/share/tether/`, `~/.config/tether/` and `~/.cache/tether/` if you also
want to reset the PC's identity.

## Companion-device step says it is skipped

On some Android builds (seen on Android 16 / One UI 8.5) the permission Tether needs
for self-managed companion registration is reserved for system apps. Tether detects
this and skips the step. Everything in Milestone 1 works without it; the only effect
is that Android 15+ may hide one-time codes from mirrored notifications until the
enhanced (adb) tier is set up.
