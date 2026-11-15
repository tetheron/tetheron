<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# tether-gtk — the Tether desktop app

`tether` is the GTK4 / libadwaita front-end for the Tether daemon (`tetherd`).
It shows your paired phones and tablets, their battery and connection state,
mirrors their notifications with actions / inline replies / dismiss, drives
pairing (QR fast path or 6-digit SAS), and handles messages, photos, files,
media, clipboard and (Milestone 3) calls: incoming-call banner, in-call window,
dialer, call log and Bluetooth call-audio setup, and (Milestone 4.1) the
enhanced tier: a set-up wizard for the developer connection and a window that
shows and controls the phone's screen. It talks **only** to the daemon over the
session D-Bus API in [`docs/dbus-api.md`](../../../docs/dbus-api.md); it has no
dependency on `tether-core` (it uses `tether-proto` for the mirror connection's
`MirrorMeta` and `InputEvent` messages).

App id: `org.tether.Tether`. License: GPL-3.0-or-later.

## Running

```sh
# from desktop/
cargo run -p tether-gtk --features mock -- --mock   # UI against an in-process fake daemon
cargo run -p tether-gtk                             # real daemon over the session bus
cargo run -p tether-gtk -- --background             # start hidden; tray icon only
cargo run -p tether-gtk --features mock -- --mock --mirror 5b7a   # only the mock phone's screen
```

| Flag | Effect |
|---|---|
| `--mock` | Use `MockBackend` (needs cargo feature `mock`, app id `org.tether.Tether.Mock` so it runs beside the real app): two fake devices, battery drain, periodic notifications, a pair request at ~8 s, `ReplyRequested` at ~30 s (notification) and ~50 s (`thread:<id>`), 20 SMS/MMS threads, 40 contacts, a playing media session, volumes, dual SIM/Wi-Fi, a 300-item photo index with generated thumbnails, progressing transfers, an incoming file at ~14 s, an incoming message every 25 s, phone clipboard pushes at ~45 s. A body containing "fail" makes a send fail. Calls (M3): an 80-entry call log with missed calls, a fake incoming call ~12 s after start and then every ~40 s (answer / decline / silence; unanswered → missed after 25 s; call waiting while a call has been active for 30 s), outgoing dial (answered after 3.5 s; a number containing "fail" yields `CallCommandFailed`), mute, audio routing, and a scripted Bluetooth pairing (discovering → pairing → confirm `482 913` → connecting → done). Generated PNGs live in `$TMPDIR/tether-mock-<pid>/`. |
| `--background` | Do not show the window on first activation; hold the process alive (tray). Used by the autostart entry. |
| `--mirror <device id>` | Open the phone-screen window of that device (a unique prefix of the id is enough). If Tether is already running, the running instance opens the window (app action `app.mirror`, parameter `(sb)`); otherwise only the mirror window is shown. `tether-cli mirror <id>` runs this. |
| `--screen-off` | With `--mirror`: start with the phone's own screen turned off. |

Enhanced tier in the mock: the phone starts `ready` over Wi-Fi with the abilities
`mirror.main`, `mirror.input`, `mirror.screen_off`, `clipboard`, `grants`; the
fake screen plays two embedded H.264 clips (360×800 and 800×360, 30 fps) with the
real MIRROR record framing over a socket pair, rotates every 9 s, and logs every
input record it receives (`RUST_LOG=tether=debug`). Pairing is scripted (waiting
7 s or until a code is entered → pairing → connecting → linking → done; code
`000000` fails), grants can be applied (`sensitive_notifications` always
refuses, to show a failure), `Restart` ends running mirrors.

Mock environment knobs (handy for screenshots): `TETHER_MOCK_BT=off|unavailable|unpaired|paired|connected`
(initial `BtState`, default `unpaired`), `TETHER_MOCK_ENHANCED=<EnhancedState>` (initial state of
the phone screen, default `ready`; `not_set_up` shows the wizard path), `TETHER_MOCK_ADB=missing|too_old`,
`TETHER_MOCK_ROTATE=<seconds>` (fake screen rotation, `0` = never), `TETHER_MOCK_FIRST_CALL=<seconds>` (first fake
incoming call), `TETHER_MOCK_QUIET=1` (no scripted pair request / reply requests,
which pop dialogs and switch tabs).

A second `tether` launch while one is running just presents the existing
window (GApplication uniqueness). `RUST_LOG=tether=debug` prints every backend
event.

If `tetherd` is not on the bus the window shows *"Tether service is not
running"* with a **Start service** button that runs
`systemctl --user start tetherd.service` and then polls the bus for a few
seconds (which also triggers D-Bus activation when a service file exists). The
UI recovers automatically whenever the name appears or disappears
(`NameOwnerChanged`).

### Cargo features

| Feature | Default | Purpose |
|---|---|---|
| `tray` | on | StatusNotifierItem tray icon via `ksni`. Degrades silently when no `StatusNotifierWatcher` is present (GNOME needs an AppIndicator extension). |
| `mirror` | on | Video in the phone-screen window: GStreamer (gstreamer-rs 0.23) with `gst-plugin-gtk4` 0.13 linked statically (ADR-0018). Needs `libgstreamer1.0-dev` and `libgstreamer-plugins-base1.0-dev`. Without it the window still opens and the navigation buttons work, but a "No video in this build" page replaces the picture. |
| `mock` | off | Enables `--mock`. |

## Layout

```
crates/tether-gtk/
├── Cargo.toml                bin "tether"; gtk4 0.9 (v4_14), libadwaita 0.7 (v1_5), zbus 5 (tokio),
│                             optional gstreamer 0.23 + gst-plugin-gtk4 0.13 (feature `mirror`)
├── build.rs                  glib_build_tools::compile_resources → tether.gresource
├── README.md
├── data/
│   ├── tether.gresource.xml  embeds style.css + icons under /org/tether/Tether/
│   ├── style.css             SAS code, QR frame, small tweaks
│   ├── org.tether.Tether.desktop
│   ├── org.tether.Tether.metainfo.xml   AppStream (GPL-3.0-or-later)
│   ├── icons/hicolor/{scalable,symbolic}/apps/org.tether.Tether{,-symbolic}.svg
│   └── mock/mirror-{portrait,landscape}.h264   test clips (mock phone screen, decode tests)
└── src/
    ├── main.rs               args, tracing, tokio runtime (entered on the GTK thread), gresource
    ├── application.rs        TetherApplication: backend, device ListStore, event loop, actions, tray bridge
    ├── window.rs             TetherWindow: NavigationSplitView, sidebar, per-device pages, pairing prompts
    ├── config.rs             $XDG_CONFIG_HOME/tether/gtk.toml + autostart .desktop
    ├── util.rs               status lines, battery icons, relative time
    ├── clipboard.rs          ADR-0013 clipboard sync (GDK watch, loop guard, Wayland fallback notification/toast)
    ├── calls/                M3 call windows: CallUi lifecycle manager (mod.rs), banner.rs (incoming call),
    │                         in_call.rs (timer, mute, PC/Phone/Speaker, hang up, other calls), x11.rs (keep-above via wmctrl)
    ├── enhance/              M4.1 enhanced tier: EnhanceUi (mod.rs, one wizard per device, routes AdbPairingChanged),
    │                         status_row.rs ("Phone screen" row: state text + action), wizard.rs (intro → phone →
    │                         pair by QR/code or USB → progress → permissions → done)
    ├── mirror/               M4.1 phone screen: MirrorUi (mod.rs), window.rs (header bar, input controllers, session),
    │                         framing.rs (MIRROR records, config merging, Annex-B), input.rs (letterbox, key tables,
    │                         shortcuts), session.rs (reader/writer threads on the fd), pipeline.rs (feature `mirror`:
    │                         decoder choice, appsrc → gtk4paintablesink), clips.rs (embedded test clips)
    ├── backend/
    │   ├── mod.rs            Backend trait + typed models for every M1–M4 D-Bus member, BackendEvent
    │   ├── calls.rs          M3 call types (Call, CallLogEntry, BtState, …) + merge/timer/gating helpers
    │   ├── enhance.rs        M4 types (EnhancedState, AdbState, grants, mirror options) + state → text/action mapping,
    │   │                     adb QR payload and pairing-code checks
    │   ├── dbus.rs           zbus proxies (Daemon1, Device1), dict converters, per-device signal dispatch
    │   ├── mock.rs           MockBackend (feature `mock`); mock/enhance.rs is its enhanced tier and fake phone screen
    │   └── mock_data.rs      deterministic fake contacts/threads/photos + cairo→PNG rendering
    ├── models/               DeviceObject (+typed signals), Conversation/Transfer/MediaItem/Notification/CallLog objects
    ├── widgets/
    │   ├── device_page.rs    AdwViewStack Overview/Messages/Calls/Photos/Files, switcher ↔ bottom bar, call banner, file drop target
    │   ├── calls_view.rs     Calls tab: Bluetooth status, call log (day headers, infinite scroll), dialer; Recents/Keypad toggle when narrow
    │   ├── dialer.rs, call_log_row.rs, bt_status_row.rs
    │   ├── overview_page.rs  status header (battery, SIM, Wi-Fi), pairing card, phone controls, notifications
    │   ├── media_card.rs     now playing: art, transport, seek, music volume
    │   ├── messages_view.rs  thread list + search, nested split view
    │   ├── conversation_view.rs  bubbles, day separators, infinite scroll, new-message recipients
    │   ├── message_bubble.rs, composer.rs, thread_row.rs, avatar.rs
    │   ├── photos_view.rs    GridView, filters, selection, open/save/copy/delete, drag-out
    │   ├── photo_tile.rs, file_provider.rs (deferred text/uri-list provider)
    │   ├── files_view.rs, transfer_row.rs
    │   └── device_row.rs, notification_row.rs, qr_paintable.rs
    ├── dialogs/              qr, add_address, preferences, app_settings, file_offer, image_viewer, bt_pairing
    └── tray.rs               ksni Tray (feature `tray`)
```

## Architecture notes

* **Backend trait.** Everything the UI needs is the `Backend` trait in
  `backend/mod.rs`, mirroring `docs/dbus-api.md` method-for-method. State
  changes arrive as `BackendEvent`s over an `async_channel`; the application
  consumes them on the GLib main context and updates GObject models that the
  widgets bind to. `DbusBackend` and `MockBackend` are the two implementations.
* **D-Bus client.** `#[zbus::proxy]` traits for `org.tether.Daemon1` and
  `org.tether.Device1`. Property reads use `Properties.GetAll` so a
  `DeviceSnapshot` is always consistent; `PropertiesChanged` payloads are merged
  into the cached snapshot (invalidated props trigger a re-read). One watcher
  task follows `NameOwnerChanged` for `org.tether.Daemon`, `DeviceAdded/Removed`,
  `QrPairingStarted` and daemon `PropertiesChanged`; one task per device follows
  its `PropertiesChanged`, `NotificationPosted/Removed`, `ReplyRequested` and
  `PairingFinished`. The `a{sv}` notification dict is converted by
  `notification_from_dict` (lenient about integer widths, unwraps nested
  variants, parses `a(usbs)` actions and `a(sstb)` messages).
* **Async model.** A multi-thread tokio runtime is created in `main` and
  *entered* on the GTK thread, so futures awaited from
  `glib::spawn_future_local` can use zbus (tokio feature) and `tokio::spawn`
  directly. ksni runs on the tokio runtime and talks back over a channel.
* **Pairing UX.** `PairState == requested_by_peer` with a SAS → `AdwAlertDialog`
  "Pair with <name>?" with *Codes match* / *Reject* / *Later*
  (`ConfirmPair` / `RejectPair`); `requested_by_us` → inline card with a
  spinner and *Cancel*; `confirming` → inline SAS with *Codes match* / *Reject*.
  `PairingFinished` → toast, QR dialog closes, device is selected.
* **Notifications.** `GtkListBox` bound to the device's `ListStore` (newest
  first). Row actions: one button per non-remote-input action
  (`ActivateNotification(key, index, "")`), *Open on phone* (`index = -1`),
  inline reply entry for the first `remote_input` action, dismiss (×) →
  `DismissNotification`. `ReplyRequested(key)` presents the window, selects
  the device and focuses that row's entry.
* **Calls (M3).** Call state lives in the device snapshot (`Calls` property,
  `CallStateChanged`); `DeviceObject` re-emits `calls-changed`,
  `call-log-changed`, `bluetooth-pairing` and `call-command-failed`. `CallUi`
  (`calls/mod.rs`) reconciles windows on every change: `IncomingCall` (or a
  ringing call seen in the list) opens the banner; the banner closes when the
  call leaves `ringing`, whichever side answered (banner, phone, or the
  daemon's notification action); a call that rang here or was dialed here
  opens the in-call window once it connects. Answer on PC / on phone follows
  `BtState` and `CallAudioOnPc` (an explicit `SetCallAudio` is sent only when
  the daemon's automatic routing would pick the other target). The Calls tab,
  dialer, call log and Bluetooth row are gated on the `calls`, `calls.dial`,
  `calllog` and `bluetooth` capabilities. `MarkCallsSeen` runs while the Calls
  tab is visible in a focused window. The call log keeps every fetched page
  in memory, merges by id (`before_ms` is inclusive) and reconciles the list
  store in place so scrolling is stable while older pages stream in. No
  in-call keypad: Android does not let non-dialer apps send DTMF (ADR-0015);
  the in-call window explains this instead. On X11 the banner is kept above
  other windows and placed top-right through `wmctrl` when installed.
* **Phone screen (M4.1).** The Overview shows a "Phone screen" group for paired
  phones when the daemon reports an `AdbState`. `EnhancedStatusRow` turns
  `EnhancedState` (+ `EnhancedDetail`, `CanRearmAdb`, `AdbTransport`) into a
  title, an explanation and one action through `backend::enhance::enhanced_status`:
  *Set up* (wizard), *Turn on* (`EnableWirelessDebugging`), *Try again*
  (`RestartHelper`) or *Open* (mirror window); a menu offers *Permissions…*,
  *Set up again…* and *Restart* once a phone is linked. The wizard says plainly
  that this gives the PC an adb shell on the phone, renders the
  `StartAdbPairing` payload (`WIFI:T:ADB;S:…;P:…;;`, validated first) with the
  same `QrPaintable` as Tether pairing, follows `AdbPairingChanged`, offers the
  six-digit code (`PairAdbWithCode`) and the USB path (`SetUpEnhanced`), then
  lists `GetGrants` with a switch per item and *Allow all* (`ApplyGrants`).
  After pairing reports `done` it waits 3 s for the daemon to link the phone
  and calls `SetUpEnhanced` only if `EnhancedState` is still not
  `starting`/`ready`. A `done` whose detail names another device is shown as
  "paired the wrong phone"; `failed`/`cancelled` is not an error.
* **Mirror window.** `StartMirror` returns `(id, fd)`. `MirrorConnection`
  owns the fd: a reader thread parses `u8 kind, u32 BE length, payload`
  records (`MirrorMeta`, video packets) and a writer thread sends kind-3
  `InputEvent` records, so neither video nor input crosses the GTK main loop.
  Every `MirrorMeta` builds a fresh pipeline on the main thread (`appsrc
  is-live do-timestamp, caps video/x-h264 byte-stream au ! h264parse !
  <decoder> ! queue leaky=downstream max 1 ! glsinkbin(gtk4paintablesink)
  sync=false`); the reader waits for it through a `FeederSlot`, merges
  codec-config packets into the next key frame and ignores the phone's PTS.
  Decoder order: `TETHER_VIDEO_DECODER`, then `vah264dec`, `nvh264dec`,
  `v4l2slh264dec`, `avdec_h264` (`max-threads=1`), `openh264dec`; the choice is
  logged (`video decoder selected`). A decoder that errors while running is
  skipped, the next one takes over and a key frame is requested
  (`ConfigureMirror{request_keyframe}`). The "connecting" placeholder stays
  until the first decoded frame; the window resizes to the frame's aspect
  ratio on every `MirrorMeta` and letterboxes otherwise. Input: left
  click/drag = touch (pointer 0), right click = Back, middle = Home, wheel =
  scroll, touchscreen fingers = pointers 1..10 (untested), keys with Ctrl/Alt
  and non-printing keys = Android key codes with meta state, everything else =
  text committed by the input method (`InputText`), Ctrl+V = `InputPaste` of
  the desktop clipboard, Ctrl+Shift+V types it, Alt+H/B/S/M/P = Home / Back /
  Recents / Menu / Power, Alt+Up/Down = volume, Alt+O = screen off, Alt+W =
  fit window, F11 or Alt+F = full screen. Coordinates are frame pixels of the
  latest `MirrorMeta`, sent with `frame_w`/`frame_h`; everything that is down
  is released on focus loss and on rotation. The window ends on `MirrorEnded`
  or end-of-file with a *Reconnect* button. "Stay on top" needs X11 and
  `wmctrl` (disabled on Wayland).
* **Settings.** UI-only settings (`show_tray`, window geometry, and for the
  phone screen `mirror_screen_off`, `mirror_software_decoding`,
  `mirror_max_size`, `mirror_bitrate`) live in
  `$XDG_CONFIG_HOME/tether/gtk.toml`; no GSettings schema is needed.
  "Start Tether in background at login" writes
  `$XDG_CONFIG_HOME/autostart/org.tether.Tether.desktop` with
  `Exec=tether --background`. Daemon settings are read/written over D-Bus.
* **Tray.** Tooltip = connected device + battery; menu = Open Tether, one
  entry per device (battery), Pairing QR…, Quit. Icon: pixmaps rendered from
  the bundled SVG (falls back to the `phone-symbolic` theme icon). While the
  tray is active, closing the window hides it and the app keeps running
  (`ApplicationHoldGuard`); *Quit* exits.

## Development

```sh
cargo build  -p tether-gtk --features mock
cargo clippy -p tether-gtk --features mock -- -D warnings
cargo test   -p tether-gtk --features mock
```

Unit tests cover the notification/message/call/call-log dict conversion,
device property merging, status-line / battery-icon formatting, address
validation, QR encoding, call-log merge/de-duplication and list reconciling,
call timers/durations, capability gating, contact matching in the dialer and
passkey formatting, and for Milestone 4: MIRROR record framing (partial reads at
every split point, oversized and malformed records), codec-config merging,
Annex-B splitting, letterbox coordinate mapping, the keyval → Android key code
table, meta state, shortcuts, scroll direction, the connection's threads over a
socket pair, `EnhancedState` → text/action, adb QR payload and pairing-code
checks, grant texts, the mock's pairing script, grants and fake screen, and
(feature `mirror`) real decodes of the embedded clips through socket → reader →
`VideoRouter` → `avdec_h264` / `openh264dec` / `nvh264dec` (each skipped when not
installed), including the rotation to a new stream size.
The UI itself is exercised with `--mock`; the window is adaptive down to
360 px (the split view collapses below 640 px).

Build requirements: `libgstreamer1.0-dev` and `libgstreamer-plugins-base1.0-dev`
(feature `mirror`; at run time `gstreamer1.0-plugins-base`, `-good`, `-gl`, and
`gstreamer1.0-plugins-bad` for `h264parse` plus `-bad` or `gstreamer1.0-libav`
for a decoder), `libgtk-4-dev`, `libadwaita-1-dev` (≥ 1.5),
`libglib2.0-dev-bin` (for `glib-compile-resources`), Rust ≥ 1.85.
