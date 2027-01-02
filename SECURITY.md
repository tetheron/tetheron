# Security policy

## Reporting a vulnerability

Please report security issues **privately** through GitHub Security Advisories:
on the repository page, *Security → Report a vulnerability*. Do not open a public
issue for anything that could let an attacker read or inject phone data, pair
without consent, or execute code on either device.

You will get an acknowledgement within 72 hours and a fix or mitigation plan
within 14 days for issues affecting a released version. We credit reporters in
the release notes unless you prefer otherwise. There is no bug bounty.

Supported versions: the latest tagged release of both the Android app and the
Linux package. Protocol-level fixes may require updating both devices.

## Threat model summary

Tetheron links one phone to one or more desktops over a network the user controls,
without any account or cloud service.

**Trust boundaries**

- Each device has a long-lived ECDSA P-256 identity; the phone's key lives in
  AndroidKeyStore (hardware-backed where available), the desktop's in
  `$XDG_DATA_HOME/tether/identity.key` (mode 0600). The device id is the SHA-256
  of the public key.
- All traffic is TLS 1.3 with mutual certificates. After pairing, each side
  **pins** the peer's key; any other key is treated as a stranger, which may only
  exchange `Hello`/`Ping`/pairing messages.
- **Pairing** is the only moment a human is in the loop: either a six-digit short
  authentication string derived from both identities and both fresh nonces,
  confirmed on both screens, or a QR code carrying a single-use secret proven by
  HMAC. In code pairing the initiator commits to its nonce before the other
  nonce is sent and reveals it afterwards (ADR-0020), so a LAN attacker who
  intercepts first contact has one guess at making both codes match
  (probability 10^-6 per attempt), or must possess the QR secret. Versions
  before 0.6.0 sent both nonces without a commitment; there an attacker in
  the middle could search for a matching code. Update both devices, or pair
  with the QR code, which was not affected.
- **Before pairing** a peer gets little: a few connections per address, frames
  of at most 64 KiB, one pairing prompt at a time, and a growing wait after a
  rejected request (`docs/reference/protocol.md`, "Limits before pairing").
- **No cloud, no telemetry.** No user data leaves the LAN unless the user adds a
  manual address or, in a future milestone, configures a relay; a relay forwards
  opaque TLS bytes and cannot read content.
- **One request to the internet**, the update check (ADR-0023): once a day the
  daemon and the Android app each ask `api.github.com` for the latest release.
  The request carries the Tetheron version and no identifier, follows no
  redirect, and its answer is used only to compare version numbers and to show
  a release page under `github.com/tetheron/tetheron/releases/`. Nothing is
  downloaded or installed from it. It can be switched off on each side.
- The desktop daemon runs as the logged-in user, never root. It exposes a D-Bus
  API on the **session** bus, so other processes of the same user can control it
  (the same trust level as any user process).
- The **enhanced tier** uses `adb`, which grants the desktop a
  shell on the phone. This is opt-in, explained in the UI, and revocable from
  the phone's developer settings. The shell helper authenticates to the daemon
  with a one-time token.

**In scope**

- Bypassing pairing or pinning; downgrade of TLS or SAS; replay of pairing
  messages; accepting a non-matching `Hello.device_id`.
- Parser issues in protobuf handling, blob/icon decoding, notification text
  rendering, or the UDP beacon that could crash or exploit either side from the
  network, especially **before pairing** (the unpaired TLS handshake and `Hello`
  are reachable by anyone on the LAN).
- Path traversal or overwrite in received files/blobs; icon cache poisoning.
- Secrets or message contents written to logs, world-readable files or the
  system clipboard without the user's action.
- Privilege issues in the `.deb` maintainer scripts, the systemd unit or D-Bus
  service file.
- Android: exported components, intent redirection, notification action
  injection, leaking data to other apps.

**Out of scope**

- A compromised phone or desktop OS, or an attacker with the user's login.
- Attacks requiring physical access to an unlocked device.
- Denial of service by flooding the LAN (we rate-limit, but a LAN attacker can
  always jam Wi-Fi).
- Weaknesses in Android's own notification/SMS permission model or in Bluetooth
  HFP (M3) that we merely use.

## Hardening checklist for contributors

- Validate every length and index coming off the wire; frames are capped at
  4 MiB and inline blobs at 256 KiB.
- Treat `Hello` from an unpaired peer as untrusted input; never show its `name`
  without escaping in UI/notification markup.
- Use `tracing` levels so that message bodies, nonces and SAS digits never
  appear above `trace`.
- Any new permission, exported component or D-Bus method gets a note in the PR
  about who can call it and what it can do.
