# tetherd D-Bus API (session bus)

Normative contract between `tetherd` and its clients (`tether` GTK app,
`tether-cli`, future shell extensions). Bus name **`org.tether.Daemon`**.
All strings UTF-8. Timestamps are Unix milliseconds (`t`).

## `/org/tether/Daemon` — interface `org.tether.Daemon1`

Properties
| Name | Type | Access | Meaning |
|---|---|---|---|
| `SelfId` | `s` | read | this desktop's device id (64 hex) |
| `SelfName` | `s` | read/write | advertised name (defaults to hostname) |
| `Version` | `s` | read | daemon version |
| `Discoverable` | `b` | read/write | publish mDNS + UDP beacon |
| `ShowDesktopNotifications` | `b` | read/write | mirror phone notifications to `org.freedesktop.Notifications` |

Methods
- `ListDevices() -> (ao paths)` — all known devices (paired, connected or merely discovered).
- `StartDiscovery()`, `StopDiscovery()` — browsing is always on while the daemon runs; these are hints to burst beacons.
- `AddManualAddress(s address)` — `host` or `host:port`; dials immediately and remembers the address.
- `GeneratePairingQr() -> (s uri)` — returns `tether://pair?...` valid 5 minutes (see docs/protocol.md). Calling again invalidates the previous one.
- `CancelPairingQr()`

Signals
- `DeviceAdded(o path)`, `DeviceRemoved(o path)`
- `QrPairingStarted(o path)` — a phone connected using the current QR; UI may show progress.

## `/org/tether/Devices/<id>` — interface `org.tether.Device1`

`<id>` is the 64-hex device id (valid D-Bus path element).

Properties (all read-only; changes emitted via `org.freedesktop.DBus.Properties.PropertiesChanged`)
| Name | Type | Meaning |
|---|---|---|
| `Id` | `s` | device id |
| `Name` | `s` | peer name |
| `Kind` | `s` | `desktop` / `phone` / `tablet` / `unknown` |
| `Paired` | `b` | trusted record exists |
| `Connected` | `b` | authenticated session up |
| `Reachable` | `b` | seen via discovery in the last 30 s |
| `Addresses` | `as` | last known `ip:port` list |
| `PairState` | `s` | `none` / `requested_by_us` / `requested_by_peer` / `confirming` / `paired` |
| `PairingSas` | `s` | 6 digits while `PairState` is `requested_by_peer` or `confirming`, else `""` |
| `BatteryLevel` | `i` | 0..100, `-1` unknown |
| `BatteryCharging` | `b` | |
| `Model` | `s` | from `DeviceInfo` |
| `Manufacturer` | `s` | |
| `OsVersion` | `s` | |
| `Capabilities` | `as` | peer's `Hello.capabilities` |
| `LastSeen` | `t` | ms since epoch |

Methods
- `RequestPair()` — we initiate; emits `PairingSas` once the peer answers.
- `ConfirmPair()` — user confirmed the SAS on this side.
- `RejectPair()`
- `Unpair()`
- `Connect()` — dial known addresses now.
- `Disconnect()`
- `GetNotifications() -> (aa{sv})` — currently visible notifications (dicts described below).
- `ActivateNotification(s key, i index, s reply_text)` — `index = -1` opens on phone; `reply_text` used for remote-input actions.
- `DismissNotification(s key)`
- `GetAppNotificationSettings() -> (a{sb})` — package → enabled.
- `SetAppNotificationsEnabled(s package, b enabled)`

Signals
- `NotificationPosted(a{sv} notification)`
- `NotificationRemoved(s key)`
- `ReplyRequested(s key)` — the user clicked a reply action on a desktop notification; the GTK app should open its reply box for that key.
- `PairingFinished(b success, s reason)`

### Notification dict (`a{sv}`)

| Key | Type | Notes |
|---|---|---|
| `key` | `s` | |
| `package` | `s` | |
| `app_name` | `s` | |
| `title` | `s` | |
| `text` | `s` | |
| `big_text` | `s` | |
| `sub_text` | `s` | |
| `when_ms` | `t` | |
| `category` | `s` | |
| `ongoing` | `b` | |
| `clearable` | `b` | |
| `silent` | `b` | |
| `conversation` | `b` | |
| `conversation_title` | `s` | |
| `icon_path` | `s` | absolute path to cached PNG or `""` |
| `app_icon_path` | `s` | absolute path or `""` |
| `has_content_intent` | `b` | |
| `actions` | `a(usbs)` | `(index, title, remote_input, placeholder)` |
| `messages` | `a(sstb)` | `(sender, text, ts_ms, from_self)` |

## Files

- Config: `$XDG_CONFIG_HOME/tether/config.toml` (`name`, `discoverable`, `show_desktop_notifications`, `manual_addresses`, `blocked_packages` per device).
- Identity: `$XDG_DATA_HOME/tether/identity.key` (PKCS#8 PEM, mode 0600), `identity.crt` (PEM).
- Trusted devices: `$XDG_DATA_HOME/tether/trusted.toml` — `[[device]] id, name, kind, cert_pem, paired_at`.
- Icon cache: `$XDG_CACHE_HOME/tether/blobs/<sha256>.png`.
- Logs: journald via `tracing`; `RUST_LOG` honoured.
