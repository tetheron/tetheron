# tetherd

The Tether daemon. It owns the identity, the TLS transport to your phone,
discovery (Avahi mDNS + UDP beacons + manual addresses), pairing, the
notification mirror and the D-Bus API (`org.tether.Daemon` on the session
bus) that the GTK app and `tether-cli` talk to. See `docs/dbus-api.md` for the
API and `docs/protocol.md` for the wire protocol.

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
```

Device ids may be given as any unique prefix.

### Without a phone

`tether-core` ships a fake phone for local development:

```sh
cargo run -p tether-core --example fake_phone -- --port 7361 --dial 127.0.0.1:7360
```

It auto-confirms the SAS (`--manual` to confirm by hand), then sends
`DeviceInfo`, `Battery` and a notification with an icon every 20 s, answers
blob requests and prints the actions/dismissals the desktop sends back.

## Files

| Purpose | Path |
|---|---|
| Config | `$XDG_CONFIG_HOME/tether/config.toml` (default `~/.config/tether/config.toml`) |
| Identity | `$XDG_DATA_HOME/tether/identity.key` (0600), `identity.crt` |
| Trusted devices | `$XDG_DATA_HOME/tether/trusted.toml` |
| Icon cache | `$XDG_CACHE_HOME/tether/blobs/<sha256>.png` |

`config.toml` is created with defaults on first start:

```toml
name = "<hostname>"
discoverable = true
show_desktop_notifications = true
manual_addresses = []
port = 7360

[devices."<device id>"]
blocked_packages = ["com.example.spam"]
```

`name`, `discoverable` and `show_desktop_notifications` can also be changed at
runtime through the D-Bus properties; the daemon writes them back to the file.
Per-app blocking is managed with `SetAppNotificationsEnabled` on the device
object.

## Networking

- TCP 7360 (TLS 1.3, ALPN `tether/1`, mutual certificates) on IPv4 and IPv6.
- UDP 7360 for discovery beacons (broadcast every 5 s while discoverable).
- mDNS `_tether._tcp` through the Avahi daemon on the system bus; if Avahi is
  not running, discovery falls back to beacons and manual addresses.

If you run a firewall, allow 7360/tcp and 7360/udp.

## Desktop notifications

Phone notifications are mirrored through `org.freedesktop.Notifications`
(`app_name = "Tether"`, `desktop-entry = org.tether.Tether`). Clicking the
notification opens it on the phone, actions are forwarded, dismissing it on the
desktop dismisses it on the phone, and a removal on the phone closes the
desktop notification. A "Reply" action emits `ReplyRequested(key)` on the
device object so the GTK app can open its reply box; on servers that advertise
`inline-reply` (KDE Plasma) the reply is typed directly into the notification.
A low-battery alert is shown once per discharge cycle when the phone drops to
15 % or below while not charging.
