# About the security model

Tether carries your notifications, messages and files between two devices,
and it can place calls and send texts in your name. This page explains how
the two devices come to trust each other, what that trust protects against,
and where it ends.

The short version: each device has its own key, the devices exchange keys once
while you watch, and afterwards each accepts only the other's key. No account,
certificate authority or server is involved.

## Identities and pinned keys

Each device generates a long-lived ECDSA P-256 key pair and a self-signed
certificate for it.

- On the phone the key is created in AndroidKeyStore, in secure hardware
  where the phone has it, and cannot be exported.
- On the desktop the key is a file in the daemon's data directory that only
  your user can read.

A device's **device id** is the SHA-256 hash of its public key, written as 64
hexadecimal characters. Nothing else in the certificate matters. Tether
ignores the certificate's dates, names and chain, so there is no expiry to
handle and no dependence on the clock.

Every connection is TLS 1.3 with a certificate on both ends. When a
connection opens, each side computes the id of the key the peer presented and
looks it up in its list of trusted devices:

- If the id is in the list, the session is **paired** and every feature is
  available.
- If it is not, the session is **unpaired**. An unpaired session may only say
  hello, keep itself alive and run the pairing exchange. Every other message
  is ignored.

Storing the peer's key and accepting only that key is called pinning. Pinning
is by key, so a new key is a new device.

P-256 was chosen over Ed25519 because AndroidKeyStore has provided
hardware-backed P-256 on every device since Android 6, while its Ed25519
support is recent and uneven across manufacturers.
[ADR-0003](../adr/0003-identity-and-pairing.md) has the full comparison.

## Pairing

Pairing is the one moment where a person decides. Everything before it is
unauthenticated and everything after it is automatic.

The threat at that moment is an attacker on the same network who answers
before the real device does, or who sits between the two devices and relays
their traffic. Tether offers two ways to pair, and both are built to defeat
that attacker.

### The six-digit code

Each side sends the other 32 random bytes. Both sides then hash the two
device ids and the two random values together and reduce the result to six
digits. This is a short authentication string (SAS). Each device shows the
digits, and you confirm on both that they match.

An attacker in the middle has a different key from the real peer, so the two
devices hash different ids and show different digits, unless the attacker is
lucky. The chance of a match is one in a million for each attempt. Only one
pairing runs at a time, it times out after 60 seconds, and a failed attempt
is visible to you as two codes that differ.

The alternative that most tools offer is comparing a key fingerprint of 64
characters. That is stronger on paper, but people skip it. Six digits are
short enough to compare. The cost is that the protection depends on you
looking: if the codes differ and you confirm anyway, you have paired with the
attacker.

### The QR code

The desktop shows a QR code that contains the desktop's device id, its
addresses and a random secret. The secret is valid for five minutes and for
one use. The phone scans the code, connects, and proves that it knows the
secret by sending a keyed hash (HMAC) of its own device id. The desktop
checks the proof and both sides pair without a prompt.

The secret travels from screen to camera and never over the network, so a
network attacker cannot produce the proof, and a wrong proof is rejected.
The phone, for its part, learned the desktop's device id from the QR code
and closes the connection if the device that answers has a different id.

What the QR code does not protect against is someone who can see your screen
during those five minutes. Treat the code like a password while it is
displayed.

[Pair and unpair devices](../how-to/pair-devices.md) has the steps for both
methods. The exact computation and test vectors are in the
[wire protocol reference](../reference/protocol.md).

## What an attacker on your network can and cannot do

Assume someone else is on your Wi-Fi, or controls the router.

They **can**:

- See that Tether is in use. Discovery announces each device's name and
  device id on the local network. The id is a hash of a public key and the
  name is one you chose. You can switch the announcements off; paired devices
  still reconnect through the addresses they remember.
- See when the devices talk and how much, though not what.
- Connect to either device as a stranger. The TLS handshake and the first
  messages are reachable by anyone on the network, because pairing has to
  start somewhere. A stranger can ask to pair, and you will see a pairing
  request you did not start. Reject it.
- Block or disturb the connection. Nothing protects against someone jamming
  your Wi-Fi.

They **cannot**, without your key or a mistake during pairing:

- Read or change what the devices send each other.
- Pretend to be your phone or your desktop after pairing. A different key is
  a different device and gets an unpaired session.
- Use any feature. An unpaired session carries only the hello, keepalive and
  pairing messages.
- Make the devices fall back to something weaker. There is no plaintext mode
  and no TLS version below 1.3.

Discovery messages themselves are not trusted. A beacon or mDNS record is a
hint about where to dial; who answers is decided by the key in the TLS
handshake.

## What is stored where

| What | Phone | Desktop |
|---|---|---|
| Own private key | AndroidKeyStore, not exportable | A file in the daemon's data directory, readable only by your user |
| Trusted peers | A file in the app's private storage: id, name and certificate of each paired desktop | A file in the daemon's data directory: id, name, kind and certificate of each paired phone |
| Synced content | Stays where Android keeps it; Tether reads it when asked | A SQLite database per phone (messages, contacts, photo index, call log, transfers) and cached files (icons, thumbnails, attachments, fetched photos) |
| Received files | The phone's Downloads | `~/Downloads/Tether` unless you change it |

[Configuration and files](../reference/configuration.md) lists the exact
paths.

The desktop cache is not encrypted by Tether. It is protected by the
permissions of your home directory, like your browser profile or your mail.
Anyone who can read your files can read your cached messages.

Losing a key means losing the identity. If you reinstall the phone app or
delete the desktop's data directory, the device has a new key and must be
paired again. The phone's key cannot be backed up or moved to a new phone.
This is accepted because it is also what makes the identity hard to steal.

## What leaves your devices

Nothing goes to any server. Tether has no account, no telemetry and no push
service. The Android app contains no Google Play Services
or Firebase code.

Data travels only between the paired devices, over the path you gave them:
your local network, or a VPN or mesh network if you entered a manual address.

A relay for use across the internet is planned for a later release
(Milestone 5). By design it forwards the encrypted TLS bytes between two
paired devices and never ends the TLS connection, so it would see which
device ids talk, when and how much, and nothing of the content. It is meant
to be self-hosted and off until you configure it. See
[About discovery and connectivity](connectivity.md).

## Unpairing and stale trust

Unpairing on either device removes the trust record there and tells the peer,
which removes its record too.

The peer may be unreachable when you unpair. Trust is then one-sided for a
while: one device still lists the other. Two rules clear that up at the next
contact.

- The device that unpaired remembers to send the unpair message the next time
  it meets the peer.
- A device that receives a feature message on an unpaired session answers
  with an unpair message once and ignores the rest. The side that still
  believed in the pairing then drops it.

One-sided trust never opens a door. A session is paired only on a device that
has the peer's key in its own list, and that device does not send or accept
feature data otherwise.

Unpairing removes trust. If you want the phone's cached messages and photos
gone from the desktop as well, see
[Configuration and files](../reference/configuration.md) for where they are.

## The local boundary on the desktop

The daemon runs as your user, never as root, and offers its API on the D-Bus
session bus. Any program that runs as you can call that API: read synced
messages, send a text, start pairing. This is the same trust that any program
running as you already has over your files and your other applications, and
Tether does not try to defend against it.

## The extra trust in the enhanced tier

The normal tier needs nothing beyond the pairing described above. The
[enhanced tier](privilege-tiers.md) adds a second, much larger grant: the
phone authorises the desktop for `adb`.

An adb authorisation gives the desktop a shell on the phone. That is far more
than Tether uses, and it is a property of adb, not of Tether. What Tether
does to keep its own use narrow:

- The enhanced tier is opt-in, and the app says what the authorisation means
  before you give it.
- By default the daemon uses its own adb server and its own adb key, apart
  from any adb you use for development.
- The shell helper connects to a listener on the desktop's loopback address.
  Any local program could connect there, so every connection must present a
  one-time token. The daemon hands the token to the helper on its standard
  input and not on the command line, where other processes could read it.
- The helper applies permission grants from a fixed list. The desktop cannot
  send it arbitrary commands.
- The helper runs as Android's `shell` user, not as the Tether app. It cannot
  read the app's private data, and the app has no way to make itself `shell`.
- Root is never required and never used.

You can withdraw the authorisation at any time on the phone, under
**Developer options**, with **Revoke USB debugging authorisations**. The
normal tier keeps working.

## Logging

Logs are for diagnosing connection problems, and people attach them to bug
reports. The project's rule is that message contents, keys, the random values
used in pairing and the pairing digits never appear in the log at any level
you would normally run. On the desktop they may appear only at the `trace`
level, which is off unless you ask for it.

A device name sent by an unpaired device is untrusted input. The project's
rule is to escape it before it is shown in the interface or in a
notification.

## Limits and non-goals

Tether does not defend against:

- A compromised phone or desktop, or an attacker who has your login. Whoever
  controls a paired device controls the link.
- Someone with physical access to an unlocked device.
- Denial of service on the local network.
- Weaknesses in what Tether builds on: Android's notification and SMS
  permission model, and Bluetooth's hands-free profile, which carries call
  audio.
- Someone who confirms a pairing code without comparing it.

Tether also does not hide that it is running, and it does not encrypt its
cache at rest.

To report a vulnerability, use the private channel described in the
[security policy](https://github.com/Manas-salian/tether/blob/main/SECURITY.md).
