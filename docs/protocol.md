# Tether wire protocol v1

Status: normative for Milestone 1. Changes require an ADR and a bump of
`protocol_version` only when incompatible.

## Transport

- TCP, fixed port **7360** on both desktop and phone. Both sides listen; either may dial.
- TLS 1.3 only, ALPN `tether/1`, mutual certificates. Certificates are self-signed
  ECDSA P-256 (SHA-256 signature). Validity is irrelevant: verifiers never check
  dates, names or chains, only the public key.
- **Device id** = lowercase hex SHA-256 of the DER `SubjectPublicKeyInfo` of the
  leaf certificate (64 chars). On Android this is `SHA-256(cert.publicKey.encoded)`.
- Verification rules (identical on both sides):
  1. Peer presents exactly one certificate. Compute `fp`.
  2. If any trusted device record has `id == fp` → session is **paired** with that device.
  3. Else accept the connection as **unpaired** (TOFU). Unpaired sessions may only
     exchange `Hello`, `Ping`/`Pong`, `PairRequest`, `PairResponse`, `PairConfirm`,
     `PairReject`, `Unpair`. Anything else is ignored and answered with one `Unpair`
     (see "Stale trust" below).
  4. The `Hello.device_id` MUST equal `fp`; otherwise close.
- If two connections to the same peer exist, the one dialled by the device with
  the lexicographically **smaller** device id is kept; the other is closed quietly
  after its `Hello` is seen.
- Framing: `u32` big-endian length (≤ 4 MiB) + protobuf `tether.v1.Envelope`.
  `seq` starts at 1 and increases by 1 per sent frame; receivers only log gaps.
- Keepalive: send `Ping` every 15 s when idle; drop the connection if nothing
  (any frame) is received for 45 s. Reconnect with exponential backoff 1 s → 60 s.
- Secondary connections: for bulk data, the sender opens another TLS connection to
  the same peer (same verification), sends one frame `StreamOpen{purpose, ref_id,
  index, size}` and then raw bytes until `size` bytes are sent or the stream is
  closed. The receiver maps `ref_id` to a pending transfer. (Not used in M1 except
  for blobs > 256 KiB, which M1 never produces.)

## Discovery

- mDNS/DNS-SD service `_tether._tcp.local`, port 7360, TXT records
  `id=<device_id>`, `name=<name>`, `kind=desktop|phone|tablet`, `pv=1`.
  Linux publishes/browses via Avahi D-Bus; Android via `NsdManager`.
- UDP beacon: protobuf `Beacon` sent to `255.255.255.255:7360` and to the
  subnet broadcast every 5 s while discoverable (desktop: always while running;
  phone: while the app is in the foreground or for 60 s after wake). Receivers
  treat beacons as hints and dial the sender's TCP port.
- Manual: user enters `host[:port]`; QR carries addresses (below).

## Pairing

Pairing runs on an unpaired session. The initiator is whichever side the user
tapped first; both flows are symmetric after the first message.

1. Initiator sends `PairRequest{nonce = 32 random bytes, qr_proof?}`.
2. Responder replies at once with `PairResponse{nonce = 32 random bytes, qr_accepted}`.
3. Both compute the **SAS**:
   ```
   (fp_lo, nonce_lo), (fp_hi, nonce_hi) = sort the two (device_id, nonce) pairs by device_id (ASCII)
   digest = SHA-256( "tether-sas-v1" || fp_lo || fp_hi || nonce_lo || nonce_hi )
   sas    = (first 4 bytes of digest as u32 big-endian) mod 1_000_000, zero-padded to 6 digits
   ```
   where `fp_*` are the 64-char ASCII hex strings and `nonce_*` the raw 32 bytes.
4. Each side shows `sas` and the peer name; the user confirms on **both** devices.
   On confirm a side sends `PairConfirm`; on reject or 60 s timeout, `PairReject{reason}`.
5. The devices are paired when a side has both sent and received `PairConfirm`.
   It then persists `{device_id, name, kind, certificate DER}` as trusted.
6. `Unpair` from either side removes the record; the receiver removes its record too.

### Stale trust

Trust can become asymmetric (one side unpaired while the other was offline). Rules:

- A side that receives a restricted frame (anything other than `Hello`, `Ping`,
  `Pong`, `Pair*`) on an **unpaired** session MUST reply with `Unpair` once and MUST
  ignore further restricted frames on that session. It SHOULD keep the connection
  open so the user can re-pair over it.
- A device that removes a pairing while the peer is unreachable MUST send `Unpair`
  on the next session with that peer.
- A device whose session dies right after `Hello` MUST apply reconnect backoff
  (1 s → 60 s); discovery hints do not bypass that backoff.

### QR fast path

The desktop renders `tether://pair?v=1&id=<device_id>&n=<url-encoded name>&a=<ip:port>&a=<ip2:port>&s=<base64url 16-byte secret>`.
The secret is single-use and valid for 5 minutes. The phone connects to the first
reachable address, and sends `PairRequest{nonce, qr_proof = HMAC-SHA256(key = secret, msg = ASCII phone device_id)}`.
If the proof is valid the desktop replies `PairResponse{nonce, qr_accepted = true}`
and immediately `PairConfirm`; the phone, having scanned the QR, auto-sends
`PairConfirm` when `qr_accepted` is true. No SAS prompt is shown on either side.
Invalid proof → `PairReject{reason = "mismatch"}`.

### Test vectors

```
fp1    = 5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915
fp2    = ad75ecdda3a53bf1323b6f6ab6c3ba3c74acf0effb7fc6402e521ab36868a837
nonce1 = 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f   (belongs to fp1)
nonce2 = 202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f   (belongs to fp2)
SAS    = 754516

fp_a   = 00 * 32 (hex "000…0"), fp_b = ff * 32 (hex "fff…f"), both nonces = 32 zero bytes
SAS    = 246492

qr_secret (16 bytes) = 000102030405060708090a0b0c0d0e0f
qr_proof for requester fp2 = 9c62474aca6bd1420e62c94879ee5cb6a2c8fd7ac73d6c451d0c30f5b7596565
```

## Session flow after pairing

1. `Hello` both ways (capabilities exchanged).
2. Phone sends `DeviceInfo` and `Battery` immediately, then `Battery` on change
   (level change or charging state change).
3. Phone sends `NotificationPosted` for every currently active notification
   (filtered, see below) and then live updates; `NotificationRemoved` on removal.
4. Desktop requests icons by `BlobRequest{hash}`; phone answers `Blob`. Desktop caches by hash.
5. Desktop sends `NotificationActionRequest` / `NotificationDismiss`; phone acts and
   the resulting removal flows back as `NotificationRemoved`.

### Notification filtering on the phone

Skip: the phone app's own notifications, group summaries, `FLAG_ONGOING_EVENT`
foreground-service notifications unless the user opted in, media transport
notifications (`CATEGORY_TRANSPORT`, handled by the media feature later),
notifications from packages in the user's blocklist. Everything else is sent,
including silent ones (flagged `silent`).

## Capabilities (M1)

`battery`, `deviceinfo`, `notifications`, `notifications.reply`, `blobs`.
A feature is active only when both sides list the required capability.
