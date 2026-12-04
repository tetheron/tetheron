# About the architecture

This page describes the parts Tether is made of, why they are split the way
they are, and how they talk to each other. It ends with one notification
followed from the phone to the desktop and back.

## Two products, one protocol

Tether is two products that are useless without each other: an Android app
and a set of Linux programs. They share one wire protocol, and that protocol
grows with every feature.

Both products live in one repository, and the protocol is defined once, in
`proto/tether/v1/*.proto`. The Rust side and the Kotlin side generate their
message types from those files at build time; neither side has hand-written
message types. A protocol change is therefore one pull request that touches
the schema, the desktop and the phone together.
[ADR-0001](../adr/0001-monorepo-and-stacks.md) records this choice and the
alternatives: separate repositories were rejected because every protocol
change would need three coordinated pull requests.

The same record explains the language choices. The phone app is Kotlin with
Jetpack Compose and requires Android 14, because Android 14 is where the
foreground service type that Tether depends on appeared; supporting older
versions would mean a second code path for services and permissions. The
desktop is Rust with GTK 4 and libadwaita, because the daemon has to hold TLS
connections, speak D-Bus and decode video in one binary without a runtime,
and because the target desktops (Cinnamon, GNOME) are GTK-based.

## The whole picture

```text
  Android phone                                      Linux desktop
 +-------------------------------+                  +------------------------------------------+
 | Tether app (Kotlin/Compose)   |                  |  tetherd  (Rust, systemd user service)   |
 |  TetherService (foreground    |  TLS 1.3 / TCP   |   identity + pinning   pairing (SAS/QR)  |
 |   service, connectedDevice)   |<================>|   discovery (Avahi mDNS + UDP beacon)    |
 |  NotificationListenerService  |  port 7360       |   sessions + features: notifications,    |
 |  SMS/MMS, contacts, calls,    |  protobuf        |   messages, contacts, media, files,      |
 |  media sessions, MediaStore,  |  Envelope        |   photos, clipboard, calls, apps         |
 |  clipboard, app list          |  + secondary     |   SQLite cache per phone, MPRIS player   |
 |  NsdManager + UDP beacon      |  TLS streams     |   adb, phone audio, webcam               |
 |                               |                  |        |                                 |
 |  P-256 key in AndroidKeyStore |                  |        |  D-Bus  org.tether.Daemon       |
 +-------------------------------+                  |        v         (session bus)           |
        ^                                           |  +-------------+  +------------+         |
        | Bluetooth hands-free (call audio)         |  | tether      |  | tether-cli |         |
        +------------------------------------------>|  | GTK4/adw    |  +------------+         |
                                                    |  | tray (SNI)  |                         |
 +-------------------------------+                  |  +-------------+   org.freedesktop.      |
 | Shell helper                  |  adb reverse     |        ^           Notifications         |
 | org.tether.shell.Main         |  tunnel,         |        | mirror connection               |
 | (same APK, runs as `shell`,   |  one-time token  |        | (file descriptor)               |
 |  started by tetherd over adb) |<================>|  tetherd listener on 127.0.0.1           |
 +-------------------------------+  ShellEnvelope   +------------------------------------------+
                                    + media streams
```

The webcam path in the daemon is built but not yet released; it ships with
0.5.0. Everything else in the diagram is in 0.4.1.

## The desktop side

The desktop side is three programs and one interface between them.

- **`tetherd`**, the daemon, is the only process that talks to the phone. It
  owns the device identity, the TLS listener and dialler, discovery, pairing,
  the sessions, every feature and the caches. It runs as a systemd user
  service and can also be started on demand through D-Bus activation.
- **`tether`**, the desktop app, is a D-Bus client. It shows what the daemon
  knows and sends the daemon what you ask for. It also provides the tray
  icon, because a tray icon needs a long-lived process with a menu.
- **`tether-cli`** is a second D-Bus client, for scripts and for support.
- **The D-Bus API** `org.tether.Daemon` on the session bus is the only
  interface between the daemon and any user interface. It is a documented
  contract; see the [D-Bus API](../reference/dbus-api.md).

The reason for the split is that syncing must keep working when no window is
open: notifications must appear, files must arrive, the battery level in the
tray must update. With the daemon separate, the app can be closed, crash or be
replaced without dropping the connection to the phone. A stable API also
allows more than one front end; the app and the command-line tool are two,
and a GNOME Shell extension is planned as a third.

The daemon posts desktop notifications itself, through the standard
`org.freedesktop.Notifications` service, so they appear with no Tether window
open.

The daemon runs as you, never as root, and on the session bus. It needs your
notification service and your files, and a system service running as a
dedicated user could reach neither. The unit is tied to the graphical
session, so the daemon stops when you log out.

[ADR-0006](../adr/0006-linux-process-model.md) records the alternatives. A
single app with the daemon built in was rejected because closing the window
would disconnect the phone. A GNOME Shell extension as the whole product was
rejected because it would exclude Cinnamon, KDE and Xfce.

This design has a cost: every feature needs a D-Bus surface as well as a
protocol surface.

## The phone side

The phone side is one APK with three entry points that Android treats very
differently.

- **`TetherService`** is a foreground service of type `connectedDevice`. It
  holds the connection to the desktop for hours with the screen off and shows
  one silent, permanent notification. Android offers this service type for
  apps that maintain a connection to an external device.
  [About discovery and connectivity](connectivity.md) explains what else the
  phone needs to keep it alive.
- **The notification listener** is a `NotificationListenerService`. Android
  binds it when you grant notification access. It is kept small and forwards
  what it sees to the service.
- **The shell helper** is a second program inside the same APK. It is not
  part of the app. The desktop starts it through `adb`, and it runs as
  Android's `shell` user, which may do things no installed app may do:
  capture the display, inject input, create virtual displays, capture audio.
  It exists only in the enhanced tier.

The helper is separate because Android does not let a normal app do what
screen mirroring needs, and the `shell` user is the one route to those
abilities that needs neither root nor a partnership with the phone's
manufacturer. Packing the helper into the app's own APK means there is one
file to install and the helper always matches the app's version. The helper
has no identity of its own and is not the paired peer, so it speaks its own
small protocol to the daemon, gated by a one-time token, and not the main
protocol. [About privilege tiers and adb](privilege-tiers.md) covers this in
full.

[ADR-0005](../adr/0005-android-background-model.md) records the background
model of the app.

## The wire protocol in outline

The devices talk over TCP port 7360. Both sides listen and either may dial,
because the phone may be unreachable while it dozes and the desktop may be
asleep when the phone comes home. When both dial at once, a fixed rule keeps
one of the two connections.

- **Encryption and authentication.** Every connection is TLS 1.3 with a
  certificate on both ends. There is no plaintext mode. The certificates are
  self-signed; what matters is the key, which each side pins when you pair.
  See [About the security model](security-model.md).
- **Framing.** Each frame is a four-byte length followed by one protobuf
  `Envelope` that holds exactly one message. Frames are capped at 4 MiB.
- **Capabilities.** On connecting, each side sends a `Hello` with a list of
  capability strings such as `notifications`, `messages` or `calls`. A feature
  is active only when both sides list what it needs. This is how an old and a
  new build keep working together, and how the phone tells the desktop that a
  permission is missing: it does not advertise a capability whose permission
  it does not hold.
- **Secondary streams.** The first connection is the control connection. Bulk
  data (files, photos, message attachments) never travels on it. The side
  that has the bytes opens another TLS connection to the same peer, sends one
  header frame and then the raw bytes.

Protobuf was chosen because it has code generators for both Kotlin and Rust
and tolerates unknown fields, so the two sides share a schema and can evolve
separately. TCP with TLS was chosen over QUIC because no maintainable QUIC
implementation existed for Android that did not bring in Google-shipped or
native code; the framing is independent of the transport, so QUIC can be
added later. Adopting KDE Connect's protocol was considered and rejected for
reasons of transport and pairing that
[ADR-0002](../adr/0002-wire-protocol.md) sets out.

Separate connections for bulk data were chosen over cutting files into
control frames, because a large transfer on the control connection would
stall notifications and media controls behind it. The price is one TLS
handshake per stream. [ADR-0014](../adr/0014-secondary-streams.md) has the
comparison.

The [wire protocol reference](../reference/protocol.md) is the normative
description.

## Where the desktop keeps data

Messages, contacts and the photo index must outlive a window, so the cache
lives in the daemon and not in the app. The daemon keeps one SQLite database
per paired phone. Large binary items (attachments, thumbnails, fetched
photos) are files in the daemon's cache directory, and the database refers to
them by path. [Configuration and files](../reference/configuration.md) lists
the locations.

D-Bus suits paged method calls and change signals, and does not suit
megabytes of data. Clients therefore ask the daemon for a page of rows, and
for bulk data they get a file path in the daemon's cache.

Media control uses a standard interface. For each connected phone that has
a media session, the daemon exports an MPRIS player. MPRIS is how Linux
desktops connect media keys, panel applets and tools such as `playerctl` to
players, so all of those control the phone without any Tether window. The
player lives in the daemon for the same reason as the cache: in the app it
would disappear when the app closes.

The clipboard is the exception to "everything in the daemon". On Wayland a
program can read the clipboard only while it has focus, so the desktop app
watches and sets the clipboard. When the app is not running, the daemon
covers for it with `wl-copy` or `xclip`, and on X11 it also watches for
desktop changes.

[ADR-0013](../adr/0013-desktop-data-layer-m2.md) records these decisions.

## A notification, end to end

This is the path of one chat message notification.

1. A chat app on the phone posts a notification. Android hands it to
   Tether's notification listener.
2. The phone app filters it. Tether's own notifications, group summaries,
   ongoing foreground-service notifications, media transport notifications
   and apps on your blocklist are dropped.
3. The app sends a `NotificationPosted` message on the control connection.
   The icon is not in the message; the message carries the icon's SHA-256
   hash.
4. The daemon receives the message. If it has no icon with that hash, it
   sends a `BlobRequest` and the phone answers with the image. The daemon
   stores the image under its hash, so each icon crosses the network once.
5. The daemon posts a desktop notification through
   `org.freedesktop.Notifications`, with the phone notification's actions as
   buttons. It also emits a `NotificationPosted` signal on D-Bus, and the
   desktop app, if it is running, adds the notification to its list.
6. You click **Reply**. Desktop notification pop-ups have no standard for
   typing a reply inside them, so the daemon emits `ReplyRequested` and the
   desktop app opens its reply box.
7. You type and send. The app calls the daemon over D-Bus, and the daemon
   sends a `NotificationActionRequest` with your text to the phone.
8. The phone app fills the text into the notification's reply action and
   fires it. The chat app sends the message, exactly as if you had replied
   from the phone's notification shade.
9. When the chat app removes its notification, the phone sends
   `NotificationRemoved`, and the daemon closes the desktop notification.

Three properties of the design show in this path. The daemon does all the
work up to step 5, so the notification appears with the app closed. The app
is needed only for the reply box. And the chat app never learns that the
reply came from a desktop: Tether uses the action the notification itself
offered.

## Further reading

- [About the security model](security-model.md)
- [About discovery and connectivity](connectivity.md)
- [About privilege tiers and adb](privilege-tiers.md)
- [Wire protocol](../reference/protocol.md) and
  [D-Bus API](../reference/dbus-api.md)
- [Repository layout](../contributing/repository-layout.md)
