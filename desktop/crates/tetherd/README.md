# tetherd

The Tetheron daemon. It owns the identity, the TLS transport to your phone,
discovery (Avahi mDNS + UDP beacons + manual addresses), pairing, the
notification mirror, the per-phone SQLite cache (messages, contacts, photo
index, transfers, call log), bulk transfers, the MPRIS player per phone,
clipboard sync, calls (control, ringtone, Bluetooth hands-free setup and call
audio routing through PipeWire) and the D-Bus API (`org.tether.Daemon` on the session
bus) that the GTK app and `tether-cli` talk to. See `docs/reference/dbus-api.md` for the
API and `docs/reference/protocol.md` for the wire protocol.

## Run from the source tree

```sh
cd desktop
RUST_LOG=info cargo run -p tetherd
```

`RUST_LOG` follows `tracing_subscriber::EnvFilter` syntax; `RUST_LOG=debug` or
`RUST_LOG=tether_core=trace,tetherd=debug` are handy while developing. Logs go
to stderr, so journald captures them when the daemon runs as a user service.
`SIGTERM`/`SIGINT` shut the daemon down cleanly (sessions closed, mDNS
withdrawn, bus name released).

In a second terminal:

```sh
cargo run -p tether-cli -- self            # our id, name, settings
cargo run -p tether-cli -- devices         # discovered / paired devices
cargo run -p tether-cli -- qr              # pairing QR code for the phone app
cargo run -p tether-cli -- watch           # stream events
cargo run -p tether-cli -- pair <id-prefix>        # start SAS pairing from the desktop
cargo run -p tether-cli -- confirm <id-prefix>     # confirm a pairing the phone started
cargo run -p tether-cli -- notifications <id-prefix>
cargo run -p tether-cli -- notify-act <id> <key> <index> [text]
cargo run -p tether-cli -- dismiss <id> <key>
cargo run -p tether-cli -- add 192.168.0.42        # manual address (host[:port])
cargo run -p tether-cli -- unpair <id-prefix>
cargo run -p tether-cli -- disconnect <id> | connect <id>     # hold / resume
cargo run -p tether-cli -- conversations <id>; messages <id> <thread>; send <id> <number> <text> [--attach f]
cargo run -p tether-cli -- contacts <id>; status <id>; media <id> [toggle|next|prev]; volume <id> music 7
cargo run -p tether-cli -- dnd <id> priority; ring <id> [stop]; clipboard <id> send <text> | get
cargo run -p tether-cli -- send-file <id> <paths…>; transfers <id>; photos <id> [screenshot]; fetch <id> <mid>
cargo run -p tether-cli -- calls <id>; answer <id>; hangup <id>; dial <id> <number>; mute <id> on; audio <id> pc|phone|speaker
cargo run -p tether-cli -- calllog <id>; bt <id> status|pair|connect|disconnect
```

`tether-cli --help` lists every command; `confirm`/`pair` take `--yes` for
scripts (without a TTY they refuse instead of guessing).

Debug instances can run next to an installed daemon with `TETHER_BUS_NAME`
(e.g. `org.tether.Debug`), `TETHER_PORT` and `TETHER_PEER_PORT`; `tether-cli`
honours `TETHER_BUS_NAME` too.

Device ids may be given as any unique prefix.

### Without a phone

`tether-core` ships a fake phone for local development:

```sh
cargo run -p tether-core --example fake_phone -- --port 7361 --dial 127.0.0.1:7360
```

It auto-confirms the SAS (`--manual` to confirm by hand), then sends
`DeviceInfo`, `Battery` and a notification with an icon every 20 s, answers
blob requests and prints the actions/dismissals the desktop sends back. It also
speaks every Milestone 2 flow (messages, contacts, media, photos, files,
clipboard); see `--help` for `--no-cap`, `--m1`, `--initiate` and
`--share-file`.

## Files

| Purpose | Path |
|---|---|
| Config | `$XDG_CONFIG_HOME/tether/config.toml` (default `~/.config/tether/config.toml`) |
| Identity | `$XDG_DATA_HOME/tether/identity.key` (0600), `identity.crt` |
| Trusted devices | `$XDG_DATA_HOME/tether/trusted.toml` |
| Icon / album-art cache | `$XDG_CACHE_HOME/tether/blobs/<sha256>.<ext>` |
| Per-phone database | `$XDG_DATA_HOME/tether/devices/<id>/cache.db` (SQLite) |
| Attachments, thumbnails, photos, contact photos | `$XDG_CACHE_HOME/tether/devices/<id>/…` |
| Received files | `download_dir`, default `~/Downloads/Tether` |
| Private adb key | `$XDG_DATA_HOME/tether/adb/.android/adbkey` (created by adb on first start) |

`config.toml` is created with defaults on first start:

```toml
name = "<hostname>"
discoverable = true
show_desktop_notifications = true
manual_addresses = []
port = 7360
download_dir = ""                # empty = ~/Downloads/Tether
auto_accept_files = true
clipboard_sync = "both"          # off | to_phone | from_phone | both
message_notifications = true
group_notifications_by_app = true
file_manager_entries = true      # "Send to <phone> using Tetheron" in Nemo, Files and Dolphin
call_audio_on_pc = true          # ask the phone to use this PC for calls
call_echo_cancel = true          # echo canceller while a call uses the PC's speakers and mic
call_ringtone = true
pause_media_on_call = true
adb_server = "private"           # private (own adb server and key) | shared (your own adb server)
adb_server_port = 5038           # port of the private adb server
adb_path = ""                    # empty = adb from PATH
phone_audio_source = "auto"      # auto | output | playback | playback_dup

[devices."<device id>"]
blocked_packages = ["com.example.spam"]
adb_serial = ""                  # adb serial linked to this phone (set by the enhanced tier set-up)
phone_audio = false              # play this phone's audio on the PC (the PhoneAudio switch)
```

`name`, `discoverable` and `show_desktop_notifications` can also be changed at
runtime through the D-Bus properties; the daemon writes them back to the file.
Per-app blocking is managed with `SetAppNotificationsEnabled` on the device
object.

## Enhanced tier (adb)

Screen mirroring, automatic permission grants and background clipboard sync
run in a helper that the daemon starts on the phone through adb (ADR-0007,
ADR-0016, ADR-0017). It needs `adb` 34.0.0 or newer (`AdbState` on D-Bus).

- By default the daemon runs its **own adb server** (port 5038, key in the data
  directory, no USB, no mDNS), so `adb devices` and `adb kill-server` on your
  own server are unaffected. A phone on a **USB cable** is reached through your
  normal adb server instead (the one that owns USB); the daemon starts it only
  when you set up a phone by cable or one is linked. With
  `adb_server = "shared"` everything goes through your own server and key.
- Set-up over Wi-Fi: `tether-cli enhance <id> pair` shows a QR code for
  Developer options > Wireless debugging > Pair device with QR code
  (`enhance <id> code <6 digits>` for the pairing-code dialog). Over USB:
  plug the phone in, accept the debugging prompt, `tether-cli enhance <id> setup`.
- `tether-cli enhance <id> status` shows `EnhancedState`; `grants [apply]`,
  `restart`, `rearm` and `tether-cli mirror <id> [--screen-off]` do the rest.
- The helper runs only while the phone is connected over Tether and
  authorised over adb; it is restarted with back-off when it exits and its
  output is logged at debug level (`RUST_LOG=info,tetherd=debug`).
- Debug instances: `TETHER_ADB_PORT` overrides `adb_server_port`.

### Apps and phone audio

- `tether-cli apps <id>` lists the phone's launchable apps (sent by the normal
  app, cached in the per-phone database, icons in the blob cache);
  `tether-cli app <id> <package>` opens one in its own window.
- `tether-cli phone-audio <id> on|off` plays the phone's audio on this PC. The
  helper captures it as Opus; the daemon decodes it with GStreamer (`appsrc !
  opusdec ! audioconvert ! audioresample ! pulsesink`, falling back to
  `pipewiresink`, then `autoaudiosink`). The stream shows up in the mixer as
  "Tetheron: <phone name>". `phone_audio_source = "auto"` uses the first source
  the phone supports: `output` (everything, the phone goes silent), `playback`
  (app playback, phone silent), `playback_dup` (the phone keeps playing too).
- The capture is stopped while a call exists on the phone and resumes
  afterwards, so it never competes with call audio.
- Build without GStreamer: `cargo build -p tetherd --no-default-features`
  (`PhoneAudioState` is then `unsupported`). Runtime packages:
  `gstreamer1.0-plugins-base` (Opus), `gstreamer1.0-plugins-good` (PulseAudio sink).

## Networking

- TCP 7360 (TLS 1.3, ALPN `tether/1`, mutual certificates) on IPv4 and IPv6.
- UDP 7360 for discovery beacons (broadcast every 5 s while discoverable).
- mDNS `_tether._tcp` through the Avahi daemon on the system bus; if Avahi is
  not running, discovery falls back to beacons and manual addresses.

If you run a firewall, allow 7360/tcp and 7360/udp.

## Desktop notifications

Phone notifications are mirrored through `org.freedesktop.Notifications`
(`app_name = "Tetheron"`, `desktop-entry = org.tether.Tether`). Clicking the
notification opens it on the phone, actions are forwarded, dismissing it on the
desktop dismisses it on the phone, and a removal on the phone closes the
desktop notification. A "Reply" action emits `ReplyRequested(key)` on the
device object so the GTK app can open its reply box; on servers that advertise
`inline-reply` (KDE Plasma) the reply is typed directly into the notification.
A low-battery alert is shown once per discharge cycle when the phone drops to
15 % or below while not charging.

New incoming messages get their own notification (sender name, snippet, Reply
opens the thread in the app); the phone's mirrored SMS-app notification is
suppressed while message sync is active so you do not see both. Received files
and incoming pair requests also post notifications.

## Calls

Call control and the call log travel over the Tether connection and work
without Bluetooth. Call audio on the PC uses PipeWire's Bluetooth hands-free
role (ADR-0015): the phone opens the audio link, PipeWire creates the phone's
call nodes and WirePlumber links them to the default sink and source. The
daemon follows the graph once a second during a call (`CallAudio`), adds
missing links, runs a WebRTC echo canceller (`pipewire -c` child process)
when no headset is used, and can hand the audio back to the phone. It needs
`pw-dump`, `pw-link`, `pw-metadata`, `wpctl` and `pipewire` on `PATH`
(`pipewire-bin`, `wireplumber`). Behaviour: `docs/reference/dbus-api.md` "Call audio";
background and debugging: `docs/notes/2026-11-15-call-audio-spike.md`.

## Clipboard

The GTK app sets and watches the desktop clipboard. When the app is not
running, the daemon sets phone clipboard text with `wl-copy` (Wayland) or
`xclip` (X11) and, on X11, polls the clipboard once a second to send desktop
changes to the phone. `clipboard_sync` controls the directions.
