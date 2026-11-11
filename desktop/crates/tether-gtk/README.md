<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# tether-gtk — the Tether desktop app

`tether` is the GTK4 / libadwaita front-end for the Tether daemon (`tetherd`).
It shows your paired phones and tablets, their battery and connection state,
mirrors their notifications with actions / inline replies / dismiss, and drives
pairing (QR fast path or 6-digit SAS). It talks **only** to the daemon over the
session D-Bus API in [`docs/dbus-api.md`](../../../docs/dbus-api.md); it has no
dependency on `tether-core`.

App id: `org.tether.Tether`. License: GPL-3.0-or-later.

## Running

```sh
# from desktop/
cargo run -p tether-gtk --features mock -- --mock   # UI against an in-process fake daemon
cargo run -p tether-gtk                             # real daemon over the session bus
cargo run -p tether-gtk -- --background             # start hidden; tray icon only
```

| Flag | Effect |
|---|---|
| `--mock` | Use `MockBackend` (needs cargo feature `mock`, app id `org.tether.Tether.Mock` so it runs beside the real app): two fake devices, battery drain, periodic notifications, a pair request at ~8 s, `ReplyRequested` at ~30 s (notification) and ~50 s (`thread:<id>`), 20 SMS/MMS threads, 40 contacts, a playing media session, volumes, dual SIM/Wi-Fi, a 300-item photo index with generated thumbnails, progressing transfers, an incoming file at ~14 s, an incoming message every 25 s, phone clipboard pushes at ~45 s. A body containing "fail" makes a send fail. Generated PNGs live in `$TMPDIR/tether-mock-<pid>/`. |
| `--background` | Do not show the window on first activation; hold the process alive (tray). Used by the autostart entry. |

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
| `mock` | off | Enables `--mock`. |

## Layout

```
crates/tether-gtk/
├── Cargo.toml                bin "tether"; gtk4 0.9 (v4_14), libadwaita 0.7 (v1_5), zbus 5 (tokio)
├── build.rs                  glib_build_tools::compile_resources → tether.gresource
├── README.md
├── data/
│   ├── tether.gresource.xml  embeds style.css + icons under /org/tether/Tether/
│   ├── style.css             SAS code, QR frame, small tweaks
│   ├── org.tether.Tether.desktop
│   ├── org.tether.Tether.metainfo.xml   AppStream (GPL-3.0-or-later)
│   └── icons/hicolor/{scalable,symbolic}/apps/org.tether.Tether{,-symbolic}.svg
└── src/
    ├── main.rs               args, tracing, tokio runtime (entered on the GTK thread), gresource
    ├── application.rs        TetherApplication: backend, device ListStore, event loop, actions, tray bridge
    ├── window.rs             TetherWindow: NavigationSplitView, sidebar, per-device pages, pairing prompts
    ├── config.rs             $XDG_CONFIG_HOME/tether/gtk.toml + autostart .desktop
    ├── util.rs               status lines, battery icons, relative time
    ├── clipboard.rs          ADR-0013 clipboard sync (GDK watch, loop guard, Wayland fallback notification/toast)
    ├── backend/
    │   ├── mod.rs            Backend trait + typed models for every M1/M2 D-Bus member, BackendEvent
    │   ├── dbus.rs           zbus proxies (Daemon1, Device1), dict converters, per-device signal dispatch
    │   ├── mock.rs           MockBackend (feature `mock`)
    │   └── mock_data.rs      deterministic fake contacts/threads/photos + cairo→PNG rendering
    ├── models/               DeviceObject (+typed signals), Conversation/Transfer/MediaItem/Notification objects
    ├── widgets/
    │   ├── device_page.rs    AdwViewStack Overview/Messages/Photos/Files, switcher ↔ bottom bar, file drop target
    │   ├── overview_page.rs  status header (battery, SIM, Wi-Fi), pairing card, phone controls, notifications
    │   ├── media_card.rs     now playing: art, transport, seek, music volume
    │   ├── messages_view.rs  thread list + search, nested split view
    │   ├── conversation_view.rs  bubbles, day separators, infinite scroll, new-message recipients
    │   ├── message_bubble.rs, composer.rs, thread_row.rs, avatar.rs
    │   ├── photos_view.rs    GridView, filters, selection, open/save/copy/delete, drag-out
    │   ├── photo_tile.rs, file_provider.rs (deferred text/uri-list provider)
    │   ├── files_view.rs, transfer_row.rs
    │   └── device_row.rs, notification_row.rs, qr_paintable.rs
    ├── dialogs/              qr, add_address, preferences, app_settings, file_offer, image_viewer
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
* **Settings.** UI-only settings (`show_tray`, window geometry) live in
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

Unit tests cover the notification-dict conversion, device property merging,
status-line / battery-icon formatting, address validation and QR encoding.
The UI itself is exercised with `--mock`; the window is adaptive down to
360 px (the split view collapses below 640 px).

Build requirements: `libgtk-4-dev`, `libadwaita-1-dev` (≥ 1.5),
`libglib2.0-dev-bin` (for `glib-compile-resources`), Rust ≥ 1.85.
