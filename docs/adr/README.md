# Architecture Decision Records

Tetheron records every decision that is expensive to reverse as an ADR in this
directory, following the MADR-style template in
[`0000-adr-template.md`](0000-adr-template.md). The decision table in
[`../roadmap.md`](../roadmap.md) is the index of record; the files below are the
full reasoning.

Process: copy the template to `NNNN-short-title.md` (next free number), open a
pull request with status `proposed`, discuss in the PR, merge as `accepted`.
Superseding an ADR means writing a new one and changing the old one's status to
`superseded by ADR-NNNN`; never edit an accepted decision in place beyond
typo fixes and cross-links. See [Submit a pull request](../contributing/pull-requests.md).

| ADR | Title | Status |
|---|---|---|
| [0001](0001-monorepo-and-stacks.md) | Monorepo, language stacks and shared protobuf schemas | accepted |
| [0002](0002-wire-protocol.md) | Wire protocol: TLS 1.3 over TCP 7360, length-prefixed protobuf | accepted |
| [0003](0003-identity-and-pairing.md) | Identity and pairing: P-256 self-signed certificates, pinning, SAS, QR | accepted (pairing exchange amended by ADR-0020) |
| [0004](0004-discovery.md) | Discovery: mDNS `_tether._tcp`, UDP beacon, manual address, QR | accepted |
| [0005](0005-android-background-model.md) | Android background model: `connectedDevice` FGS and CompanionDeviceManager | accepted |
| [0006](0006-linux-process-model.md) | Linux process model: `tetherd` + D-Bus + GTK app + CLI | accepted |
| [0007](0007-privilege-tiers.md) | Privilege tiers: normal vs enhanced (adb shell helper) | accepted (amended 2026-12-04) |
| [0008](0008-distribution.md) | Distribution: sideload; `.deb` first, Flatpak later | accepted (amended 2026-12-04: GitHub releases only; tarball with install script for other distributions; amended 2026-12-14: AppImage) |
| [0009](0009-licence.md) | Licence: GPL-3.0-or-later | accepted |
| [0010](0010-reachability.md) | Reachability: LAN first, path-agnostic transport, relay later | accepted |
| [0011](0011-sms-non-default-app.md) | SMS: Tether is a non-default SMS app | accepted |
| [0012](0012-disconnect-hold.md) | Intentional disconnect: `Disconnect` frame with hold semantics | accepted |
| [0013](0013-desktop-data-layer-m2.md) | Desktop data layer for M2: SQLite cache in `tetherd`, MPRIS, clipboard model | accepted (amended 2026-11-11) |
| [0014](0014-secondary-streams.md) | Bulk transfer over secondary TLS connections | accepted |
| [0015](0015-calls-and-hfp-audio.md) | Calls: control over Tether, audio over PipeWire's native HFP hands-free role | accepted (amended 2026-11-15) |
| [0016](0016-adb-integration.md) | adb integration: private adb server, QR pairing, Avahi discovery, reverse tunnel | accepted |
| [0017](0017-shell-helper.md) | Shell helper: app_process entry point in the APK, probed abilities, own protocol | accepted |
| [0018](0018-mirror-media-pipeline.md) | Mirror media pipeline on the desktop: GStreamer with a statically linked GTK4 sink | accepted |
| [0019](0019-phone-as-webcam.md) | Phone as webcam: shell-helper camera into a v4l2loopback device owned by the daemon | accepted |
| [0020](0020-pairing-commitment-and-limits.md) | Code pairing commits before it reveals; limits for peers that are not paired | accepted |
| [0021](0021-localisation.md) | Localisation of the desktop app and the daemon with gettext | accepted |
| [0022](0022-dnd-sync.md) | Do-not-disturb sync: done by the daemon, changes only, no new protocol message | accepted |
| [0023](0023-update-check.md) | Update check against GitHub releases, on by default with a switch; installing depends on how Tetheron was installed | accepted |

The project was called Tether until December 2026. Records written before
the change keep that name, as do the programs and identifiers they describe.
