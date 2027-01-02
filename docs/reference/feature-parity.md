# Feature parity: Phone Link vs Tetheron

Status legend: **planned** (not started), **in progress** (being built in the
current milestone), **partial** (shipped with documented gaps), **done**,
**n/a** (not planned, with reason). Tier is defined in
[ADR-0007](../adr/0007-privilege-tiers.md): *normal* = any Android 14+ phone with
runtime permissions and a CompanionDeviceManager association; *enhanced* = the
adb shell helper is running. Milestones are defined in [`roadmap.md`](../roadmap.md).

"OEM-gated" means Phone Link only offers the feature when *Link to Windows* ships
as a privileged system app (Samsung, HONOR, OPPO, ASUS ROG, Surface Duo at the
time of writing). Where Tetheron lists *normal* for an OEM-gated feature,
Tetheron reaches it on any phone; where it lists *enhanced*, Tetheron needs adb
but still works on any phone.

## Notifications

| Feature | Phone Link behaviour | OEM-gated | Tetheron plan | Tier | Milestone | Status |
|---|---|---|---|---|---|---|
| Notification mirroring | All active notifications appear in the PC app and as Windows toasts; per-app filter; ongoing/system ones hidden | no | Phone notifications become freedesktop notifications and appear in the GTK app; per-app blocklist; filter rules in `protocol.md` | normal | M1 | done (verified 2026-11-08) |
| Notification actions | Action buttons forwarded (e.g. "Mark as read", "Archive") | no | `NotificationActionRequest{index}` fires the Android action's PendingIntent | normal | M1 | done (verified 2026-11-08) |
| Inline reply | Reply from the toast/app for messaging apps | no | RemoteInput actions exposed as "Reply"; reply box in the GTK app (freedesktop popups have no inline-reply standard); conversation history shown from MessagingStyle | normal | M1 | done (verified 2026-11-08) |
| Dismiss sync | Dismiss on PC removes on phone and vice versa | no | `NotificationDismiss` both ways via `NotificationClosed` and `NotificationRemoved` | normal | M1 | done (verified 2026-11-08) |
| Open on phone | Clicking a notification opens the app on the phone (or in mirroring when available) | partly (mirroring part) | `index = -1` fires the content intent; opens in mirror window in enhanced tier | normal (open on phone) / enhanced (open in mirror) | M1 / M4 | done (verified 2026-11-08) / planned |
| Notification icons and app icons | App icon and large icon shown | no | Icons sent as PNG blobs by SHA-256 hash, cached on desktop | normal | M1 | done (verified 2026-11-08) |
| Badges / unread counts | Unread badge counts on the Phone Link taskbar icon and per app | no | Tray icon badge (SNI tooltip/overlay) and per-device unread count in the app | normal | M1 (count) / M2 (per app) | done (verified 2026-11-08) / planned |
| OTP / 2FA codes on Android 15+ | Delivered (Link to Windows is CDM-associated) | no | CDM association exempts Tetheron from OTP redaction; enhanced tier can additionally grant `RECEIVE_SENSITIVE_NOTIFICATIONS` | normal | M1 | done (verified 2026-11-08) |
| Do-not-disturb aware delivery | Quiet when phone DND is on | no | Honour phone DND flag; desktop-side quiet hours | normal | M2 | planned (deferred from M2) |

## Messages

| Feature | Phone Link behaviour | OEM-gated | Tetheron plan | Tier | Milestone | Status |
|---|---|---|---|---|---|---|
| SMS threads and history | Thread list, conversation view, ~30 days of history initially | no | Full history (configurable, default unlimited) from the SMS/MMS providers; SQLite cache on desktop | normal | M2 | done (verified 2026-11-11) |
| Send/receive SMS | Yes, non-default SMS app, multi-SIM selection | no | `SmsManager` multipart send per SIM; receive via providers + broadcasts ([ADR-0011](../adr/0011-sms-non-default-app.md)) | normal | M2 | done (verified 2026-11-11) |
| MMS with attachments | Send/receive images, group MMS | no | PDU encode/decode, attachments via secondary streams | normal | M2 | partial (0.2.0: receive and attachment fetch verified; send untested on a carrier) |
| Contact names and photos | Resolved from phone contacts | no | vCard delta sync with photo blobs; autocomplete in composer | normal | M2 | done (verified 2026-11-11) |
| Mark read / delete from PC | Not synced back to phone (non-default app) | no | Same limitation; desktop keeps its own read state | normal | M2 | done (documented gap) |
| RCS chats | Only Samsung Messages RCS via partnership | yes | No third-party RCS API; RCS reaches the desktop as notifications with inline reply only | n/a | - | n/a |
| Emoji / GIF picker | Emoji and GIF (Tenor) picker | no | GTK emoji chooser; no GIF service (no cloud) | normal | M2 | done (0.2.0, emoji; no GIF service) |

## Calls

| Feature | Phone Link behaviour | OEM-gated | Tetheron plan | Tier | Milestone | Status |
|---|---|---|---|---|---|---|
| Incoming call banner, answer/decline | Yes, requires Bluetooth pairing with the PC | no | `CallState` events + `TelecomManager` answer/reject; banner window + notification actions | normal (+Bluetooth) | M3 | done (0.3.0) |
| Call audio on PC | Over Bluetooth HFP (PC as hands-free) | no | PipeWire's native HFP hands-free role; guided BT pairing from the exchanged MAC; WebRTC echo cancellation on the PC microphone; default sink/source left unchanged | normal (+Bluetooth) | M3 | done (0.3.0; verified on one setup, occasional static-like noise open) |
| Dialer with contact search | Yes | no | Dialer view with contacts + history; `TelecomManager.placeCall` | normal | M3 | done (0.3.0) |
| Call log | Recent calls (~90 days) | no | Full call log via `CallLog` provider | normal | M3 | done (0.3.0) |
| In-call controls: mute, hang up, transfer to phone | Yes | no | Mute, route (`requestCallEndpointChange`) and hang up through the in-call service when bound, else `AudioManager` mute, Telecom hang up and closing the SCO link from the PC | normal (+Bluetooth) | M3 | done (0.3.0; PC / phone / loudspeaker switching needs the `MANAGE_ONGOING_CALLS` adb grant, without it only transfer to the phone) |
| In-call DTMF keypad | Limited/absent on many phones | no | Not available to non-dialer apps; documented gap, enhanced-tier experiment later | enhanced | M3 | gap (not available to non-dialer apps) |
| Ringtone on PC, pause media on ring | Yes | no | Ringtone through PipeWire (`pw-play`); pause MPRIS players on `RINGING` | normal | M3 | done (0.3.0) |

## Photos and files

| Feature | Phone Link behaviour | OEM-gated | Tetheron plan | Tier | Milestone | Status |
|---|---|---|---|---|---|---|
| Photos gallery | 2000 most recent photos and screenshots; open, copy, save, share, delete (delete on phone) | no | MediaStore query, lazy thumbnails, infinite scroll, no 2000 cap (configurable); delete with confirm (Android 14 delete request unless `MANAGE_EXTERNAL_STORAGE`) | normal | M2 | done (verified 2026-11-11) |
| Drag photos to PC apps | Drag from gallery into Explorer/apps | no | `GtkDragSource` with on-demand fetch to a temp file | normal | M2 | done (0.2.0, not yet verified on device) |
| Phone storage in File Explorer | Browse phone storage in Explorer, 30-day trash | yes (Samsung, HONOR) | FUSE mount at `~/Tether/<phone>` with file-manager bookmark; trash semantics | normal (`MANAGE_EXTERNAL_STORAGE`) / SAF fallback | M5 | planned |
| Send files PC to phone | Via Windows share sheet / drag onto Phone Link | partly (drag-drop OEM-gated) | File chooser, drop target on device page and tray; `FileOffer` + streams | normal | M2 | done (verified 2026-11-11) |
| Send files phone to PC | Link to Windows share-sheet target | no | Android share-sheet target → chosen PC → `~/Downloads/Tether/` | normal | M2 | done (0.2.0, not yet verified on device) |
| Drag and drop between phone screen and PC | Drag files into/out of the mirrored or streamed phone window | yes | Drop onto mirror window → push file and open share; drag out of mirrored app not planned | enhanced | M4 | planned |

## Screen, apps and input

| Feature | Phone Link behaviour | OEM-gated | Tetheron plan | Tier | Milestone | Status |
|---|---|---|---|---|---|---|
| Whole-screen mirroring with input | "Phone screen": mirror and control the phone with mouse/keyboard | yes | Shell helper: `SurfaceControl` capture → H.264 → GStreamer in a GTK window; input injection via `InputManager` | enhanced | M4 | done (0.4.0) |
| Screen off while mirroring ("black screen") | Yes | yes | `SurfaceControl.setDisplayPowerMode` off while streaming | enhanced | M4 | done (0.4.0) |
| App streaming (apps in separate windows) | "Apps": launch phone apps in individual windows, pin to taskbar | yes | Virtual display per app, one GTK window each; "Pin to desktop" writes a `.desktop` launcher | enhanced | M4 | done (0.4.0; not yet tested by hand against a real phone) |
| App list with icons | Yes | yes | `AppList` from shell helper (or `QUERY_ALL_PACKAGES` in normal tier for list only) | enhanced (launch) / normal (list) | M4 | done (0.4.0) |
| Phone audio on PC | Audio of streamed apps plays on PC | yes | `REMOTE_SUBMIX`/playback capture → Opus → PipeWire | enhanced | M4 | done (0.4.0; playback on the PC not yet tested by hand) |
| Keyboard and clipboard paste into phone apps | Yes | yes | Key events, text commit, paste-as-text | enhanced | M4 | done (0.4.0) |

## Clipboard, hotspot, continuity

| Feature | Phone Link behaviour | OEM-gated | Tetheron plan | Tier | Milestone | Status |
|---|---|---|---|---|---|---|
| Clipboard PC to phone | Cross-device copy/paste | yes | `Clipboard` message → `ClipboardManager.setPrimaryClip` | normal | M2 | done (verified 2026-11-11) |
| Clipboard phone to PC (manual) | n/a on non-OEM phones | - | Quick Settings tile, share-sheet target and a notification action send the current clipboard | normal | M2 | done (0.2.0, not yet verified on device) |
| Clipboard phone to PC (automatic) | Cross-device copy/paste | yes | One-time adb grants (`READ_LOGS`, `SYSTEM_ALERT_WINDOW`): the app watches ClipboardService's access-denied log line and reads the clip from an invisible activity (KDE Connect technique); shell helper later | enhanced (one-time adb grant) | M2 | done (verified 2026-11-11) |
| Instant Hotspot | One-click phone hotspot from the PC Wi-Fi list | yes | Spike: shell `cmd wifi start-softap`/`svc`; fallback: deep link to hotspot settings + push saved hotspot credentials to NetworkManager | enhanced | M5 | planned (spike) |
| Cross Device Resume / continue browsing | "Continue browsing" hand-off; 2025 Cross Device Resume for partner apps (Spotify, WhatsApp) | yes (partner/OEM) | "Continue on PC" share target and browser URL hand-off with an app mapping; "Open on phone" for URLs | normal | M5 | planned (partial parity) |
| Connected camera / phone as webcam | Windows 11 "Mobile devices": use the phone as a webcam, switch camera, effects | partial | shell-helper camera → daemon pipeline → `v4l2loopback` device "Tether Phone Camera"; camera switch, rotation, mirror, torch, zoom; no effects; needs the enhanced tier (a no-adb camera through a foreground service is not built) (ADR-0019) | enhanced | M4.3 | partial (released in 0.5.0) |

## Device status and controls

| Feature | Phone Link behaviour | OEM-gated | Tetheron plan | Tier | Milestone | Status |
|---|---|---|---|---|---|---|
| Battery level and charging | Shown in header | no | `Battery` on change; app header + tray; low-battery desktop alert (Tetheron extra) | normal | M1 | done (verified 2026-11-08) |
| Signal strength, Wi-Fi, SIM | Shown in header | no | `Connectivity` per SIM + Wi-Fi | normal | M2 | done (verified 2026-11-11) |
| Media controls | Play/pause/next/prev, volume, album art for active sessions | no | `MediaSessions` → MPRIS player per device so desktop media keys/applets work; volume control | normal | M2 | done (0.2.0; MPRIS verified over D-Bus, not yet with a playing phone) |
| Do not disturb toggle | Yes | no | `SetDnd` via `NotificationManager.setInterruptionFilter` | normal | M2 | done (verified 2026-11-11) |
| Do not disturb sync with the desktop | No (not in Phone Link) | no | Daemon copies a change between the desktop's own switch (GNOME, Cinnamon, Plasma, Xfce) and `SetDnd` / `DndState`; setting `DndSync`, off by default (ADR-0022) | normal | after 0.6.0 | done (checked on Cinnamon with a simulated phone, 2027-01-02; other desktops and a real phone open) |
| Phone volume | Yes | no | `SetPhoneVolume` for music/ring/call streams | normal | M2 | done (verified 2026-11-11) |
| Find my phone / ring | No (not in Phone Link) | - | `RingPhone`: alarm-stream ringtone + vibrate + stop screen (Tetheron extra) | normal | M2 | done (0.2.0, not yet verified on device) |
| Wallpaper in header | Phone wallpaper shown as header art | no | Optional; needs storage permission on Android 13+; low priority cosmetic | normal | M2 | planned (deferred from M2) |
| Start-menu / Mobile devices panel analogue | Windows 11 Start panel: battery, recent photos, messages at a glance | no | GTK device page + tray menu (M1); GNOME Shell extension quick-settings panel (M5) | normal | M1 / M5 | done (verified 2026-11-08) / planned |
| Device info (model, OS) | Yes | no | `DeviceInfo` shown in device page | normal | M1 | done (verified 2026-11-08) |

## Phone-side PC controls (Link to Windows app)

| Feature | Phone Link behaviour | OEM-gated | Tetheron plan | Tier | Milestone | Status |
|---|---|---|---|---|---|---|
| PC card on phone (name, battery, network) | Yes | no | `PcState` to phone; PC card in the Android app | normal | M5 | planned |
| Lock PC from phone | Yes | no | `PcCommand{LOCK}` → `loginctl lock-session` / `org.freedesktop.ScreenSaver` | normal | M5 | planned |
| Send files from phone | Share sheet → PC | no | See "Send files phone to PC" (M2); dedicated button in M5 | normal | M2 / M5 | planned |
| Clipboard history on phone | Recent PC clipboard items | yes | Clipboard history list fed by PC clipboard sync | normal | M5 | planned |
| Start mirroring from phone | Yes | yes | Phone requests `MirrorStart` on the PC (enhanced tier required) | enhanced | M5 | planned |

## Platform and reach

| Feature | Phone Link behaviour | OEM-gated | Tetheron plan | Tier | Milestone | Status |
|---|---|---|---|---|---|---|
| Multiple phones per PC | Yes, switch between phones | no | Daemon is multi-device from M1; UI sidebar lists all paired devices | normal | M1 | done (verified 2026-11-08) |
| Multiple PCs per phone | Yes | no | Phone keeps one session per paired PC | normal | M1 | done (verified 2026-11-08) |
| Works away from the LAN | Yes, via Microsoft cloud | no | LAN first; VPN/mesh via manual address today; self-hosted relay in M5 ([ADR-0010](../adr/0010-reachability.md)) | normal | M1 (LAN) / M5 (relay) | done (verified 2026-11-08) / planned |
| Account-free, no cloud | No (Microsoft account required) | - | No accounts, pinned certificates, no telemetry (Tetheron extra) | normal | M1 | done (verified 2026-11-08) |
| Permission auto-setup | n/a (OEM system app has them) | yes | Shell helper grants notification access, battery allowlist, storage, sensitive notifications | enhanced | M4 | done (0.4.0) |
| iPhone support | Basic: calls, SMS, notifications over Bluetooth (Windows 11 2023+) | no | Spike: BlueZ ANCS, MAP, PBAP, HFP from the Linux side; no iOS app | normal (Bluetooth) | M5 | planned (spike) |
| Linux desktops supported | Windows 10/11 only | - | Debian/Ubuntu-family `.deb` (M1), Flatpak (M5); tested on Cinnamon X11; the GNOME Wayland session is not yet verified | - | M1 / M5 | done (verified 2026-11-08) / planned |
| Localisation and accessibility | Yes | no | gettext + Android resources; GTK a11y, TalkBack | normal | M6 | planned |
