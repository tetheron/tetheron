# Explanation

These pages give the reasons behind Tetheron's design: the context, the
alternatives that were rejected and what each choice costs. For steps to
follow, see the [how-to guides](../how-to/index.md).

| Page | What it explains |
|---|---|
| [About the architecture](architecture.md) | The parts on the phone and the desktop, how they talk, and how a notification travels from one to the other. |
| [About the security model](security-model.md) | Device identities, pairing, what an attacker on your network can and cannot do, and what is stored where. |
| [About privilege tiers and adb](privilege-tiers.md) | Why some features need a one-time adb set-up and what that grants. |
| [About discovery and connectivity](connectivity.md) | How the devices find each other and stay connected, and why the phone app asks for what it asks. |
| [About calls and call audio](calls-and-audio.md) | Why call control uses the Tetheron connection and call audio uses Bluetooth. |
| [About screen mirroring, app windows and the webcam](screen-mirroring.md) | How the phone's screen, apps, sound and camera reach the desktop. |
| [About the licence and distribution](licence-and-distribution.md) | The GPL, the sign-off, and where the packages come from. |
| [Frequently asked questions](faq.md) | Short answers that link to the pages above. |

## Architecture decision records

A decision that is expensive to reverse is written down as an
[architecture decision record](../adr/README.md) (ADR) when it is made:
the context, the decision, its consequences and the alternatives. An ADR is
not rewritten afterwards. A decision that changes gets a new record or a
dated amendment. The records were written under the project's earlier name,
Tether, and keep it.

The explanation pages describe how things are now and link to the records
for the full reasoning. Where a page and an ADR disagree about a reason, the
ADR is right. Where they disagree about current behaviour, the
[reference](../reference/index.md) is right.
