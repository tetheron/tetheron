# ADR-0020: Code pairing commits before it reveals; limits for peers that are not paired

- Status: accepted
- Date: 2026-12-14
- Deciders: maintainer, after a review by an early tester
- Tags: `security`, `protocol`, `android`, `linux`

## Context

ADR-0003 derives the six-digit code (SAS) from both device ids and both
nonces, and states that someone in the middle of the first connection makes
both codes match with probability 10^-6. A tester showed that this does not
hold for the exchange as built.

Both nonces crossed the network in the clear, one after the other:
`PairRequest{nonce}` and then `PairResponse{nonce}`. An attacker who sits
between the two devices (ARP spoofing, or a discovery beacon that answers
first) runs one pairing with each of them and is free to pick its own nonce on
the second leg after it has seen everything on the first. It tries nonces
until the code on the second leg equals the code on the first. That is about
10^6 SHA-256 computations, well under a second. Both screens then show the
same digits and the user confirms a pairing with the attacker.

The same review pointed out that the listener gave a stranger too much: any
number of TLS sessions, each allowed frames of 4 MiB, and any number of
pairing prompts.

QR pairing is not affected. Its secret reaches the phone through the camera,
and the phone checks the desktop's certificate against the id in the code.

## Decision

**Commit, then reveal.** Code pairing has a third message. The initiator sends
`PairRequest{commitment}` with
`commitment = SHA-256("tether-pair-commit-v1" || initiator device id || nonce)`,
the responder answers `PairResponse{nonce}`, and only then the initiator sends
`PairReveal{nonce}`. The responder checks the commitment before it shows a
code. This is the pattern of Bluetooth Secure Simple Pairing (numeric
comparison) and ZRTP. Each side's nonce is now fixed before it learns the
other's, so an attacker gets one guess per attempt.

**New label for the code.** The SAS is computed with `tether-sas-v2`. A
version that still uses the old exchange can never show the same digits as a
new one by accident.

**No fallback to the old exchange.** A `PairRequest` without a commitment and
without a valid QR proof is rejected with the reason `upgrade`. A device
announces the capability `pair.commit` in `Hello`; a new version does not
start code pairing with a peer that lacks it and tells the user to update the
other device or to scan the QR code. An attacker who removes the capability
in transit only makes pairing fail.

**QR pairing keeps its frames.** Old and new versions pair with each other
through the QR code. Existing pairings are not touched: pinned certificates
stay valid.

**Limits for peers that are not paired**, on the desktop and on the phone
(numbers in `docs/reference/protocol.md`, "Limits before pairing"): a cap on
connections that have not finished the handshake, in total and per address; a
frame limit of 64 KiB until the peer is trusted; a cap on unpaired sessions,
in total and per address, where a new one replaces the oldest idle one; a rate
limit on pairing requests per address; one code prompt at a time; and a
waiting time after a rejected request that doubles from 30 seconds to
10 minutes, kept per address and per device id.

The protocol version stays 1. The change is one new field, one new message
and one new capability.

## Consequences

### Positive

- The 10^-6 bound in `SECURITY.md` holds for code pairing.
- A stranger on the network can hold a small, fixed amount of memory and can
  show at most one prompt, then has to wait.
- Nothing changes for devices that are already paired.

### Negative / risks

- Code pairing between 0.6 and an older version fails. Both programs are
  released together, the message says what to do, and the QR code still
  works across versions.
- The limits are per address. An attacker with many addresses on the same
  network can still fill the eight unpaired sessions; replacing the oldest
  idle session keeps a real device able to get in, and a network that an
  attacker controls to that degree is out of scope (`SECURITY.md`).
- A user who rejects by mistake waits 30 seconds before the other device can
  ask again. Requests started on this device are not limited, so pairing from
  this side works at once.

## Alternatives considered

- **A PAKE over the code (SPAKE2, CPace).** The code would be typed, not
  compared, and a wrong guess would be visible as a failed attempt. It needs
  a new cryptographic dependency on both stacks and a new screen on each
  side. Commit and reveal fixes the flaw with SHA-256 alone. Worth another
  look if typed codes are wanted for other reasons.
- **A longer code.** More digits raise the cost of the search but do not
  remove it; eight digits are 10^8 hashes, still seconds.
- **Commitments from both sides.** One commitment is enough: the responder
  sends its nonce before it can know the initiator's.
- **Keep accepting the old exchange from old peers.** That leaves the attack
  open for as long as either device can be made to look old.
- **QR only.** Removes the flaw, and removes pairing for desktops without a
  usable screen for a camera and for phones with a broken camera.

## Notes

Amends ADR-0003 (pairing ceremony). The limits also apply to the secondary
stream connections of ADR-0014 until the dialler's certificate is found in the
trust store.
