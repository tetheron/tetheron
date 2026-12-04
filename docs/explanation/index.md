# Explanation

These pages discuss why Tether is built the way it is. They give background,
reasons, the alternatives that were rejected and what each choice costs. They
contain no steps to follow; for those, see the
[how-to guides](../how-to/index.md).

| Page | What it explains |
|---|---|
| [About the architecture](architecture.md) | The parts of Tether on the phone and the desktop, how they talk, and how a notification travels from one to the other. |
| [About the security model](security-model.md) | Device identities, pairing, what an attacker on your network can and cannot do, and what is stored where. |
| [About privilege tiers and adb](privilege-tiers.md) | Why some features need a one-time `adb` set-up and what that grants. |
| [About discovery and connectivity](connectivity.md) | How the devices find each other and stay connected, and why the phone app asks for what it asks. |
| [About calls and call audio](calls-and-audio.md) | Why call control uses the Tether connection and call audio uses Bluetooth. |
| [About screen mirroring, app windows and webcam](screen-mirroring.md) | How the phone's screen, apps, sound and camera reach the desktop. |
| [About the clean room, the licence and distribution](clean-room.md) | The clean-room rule, the GPL, and why Tether is not on Google Play. |
| [Frequently asked questions](faq.md) | Short answers that link to the pages above. |

## Architecture decision records

Every decision that is expensive to reverse is written down as an
[architecture decision record](../adr/README.md) (ADR): the protocol, the
cryptography, the platform mechanisms, the package format, the licence. Each
record states the context at the time, the decision, its consequences and the
alternatives that were considered.

The two kinds of page do different jobs:

- An ADR is the record of one decision. It is written when the decision is
  made and is not rewritten afterwards. A decision that changes gets a new
  ADR that supersedes the old one, or a dated amendment.
- An explanation page describes how things are now. It summarises several
  ADRs, connects them and links to them for the full reasoning.

Where an explanation page and an ADR disagree about a reason, the ADR is the
record. Where they disagree about current behaviour, the
[reference](../reference/index.md) is the record.
