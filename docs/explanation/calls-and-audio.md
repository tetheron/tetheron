# Calls and call audio

Calls are the one feature in Tether that uses two connections at once. The
buttons that answer, decline and dial travel over Tether's own encrypted
connection, like notifications and messages. The voices travel over Bluetooth,
through the same hands-free profile that a car kit uses. This page explains
why the feature is split that way, what the desktop's audio system does during
a call, and where the limits that users meet come from.

For the steps, see [Make and receive calls](../how-to/make-calls.md). The
decision is recorded in
[ADR-0015](../adr/0015-calls-and-hfp-audio.md); the field work behind its
amendment is in the
[call audio spike notes](../notes/2026-11-15-call-audio-spike.md).

## Two channels for one call

```text
  Phone                                              Desktop
 +---------------------+     Tether (TLS, LAN)      +-----------------------+
 | Tether app          |<==========================>| tetherd               |
 |  call state, answer,|  state, commands, call log |  call windows, dialer |
 |  dial, mute, route  |                            |  ringtone, call log   |
 +---------------------+                            +-----------------------+
 | Android Telecom     |   Bluetooth hands-free     | BlueZ + PipeWire      |
 |  audio gateway      |<==========================>|  hands-free unit      |
 |                     |  both voices (SCO link)    |  speakers, microphone |
 +---------------------+                            +-----------------------+
```

**Control goes over Tether** because Android offers it to a normal app. With
the phone and call-log permissions, the Tether app can see the state of a
call, answer it, reject it, end it, silence the ringer, place a call and read
the call log. The desktop needs nothing more than its existing connection to
the phone. Control therefore works with Bluetooth switched off, and on a
desktop without a Bluetooth adapter.

**Audio goes over Bluetooth** because that is the route Android itself
provides for the voice of a cellular call. The audio interfaces open to a
normal app affect only the app's own sound, not the call. With the Bluetooth
Hands-Free Profile (HFP) the phone is the *audio gateway*, the other device is
the *hands-free unit*, exactly like a car kit, and Android's telephony stack
routes the call to it by itself. Phone Link on Windows handles calls the same
way: audio over Bluetooth, control and caller information over its own
channel.

The split has a cost: call audio needs a second pairing, over Bluetooth, and
the two connections can disagree. A call can be fully controllable from the
desktop while its audio stays on the phone. Tether's call windows say where
the audio is for that reason.

## How PipeWire exposes the link

On the desktop, Tether does not implement the hands-free profile. PipeWire,
the audio system of current Linux desktops, has implemented the hands-free
role in its Bluetooth support since 2021, and WirePlumber enables it by
default next to the role that makes headsets work. `tetherd` drives BlueZ for
the guided pairing and then follows what PipeWire does.

What PipeWire does was the surprise of the first field test, and it shapes
the whole feature:

- The phone's call audio appears as two **streams**, one carrying the caller's
  voice into the desktop and one carrying the microphone to the phone. They
  are not devices, as a headset's microphone and speaker would be.
- Because they are streams, WirePlumber connects them to the default speakers
  and the default microphone by itself, as it would for any voice application.
- The streams exist **only while the phone holds the audio link open**. That
  link is called SCO. When the phone closes it, the streams vanish.

Three consequences follow.

First, "the streams exist" is the reliable sign that call audio is on the
desktop. The daemon looks at the audio graph once a second during a call. That
is how the **PC** button in the in-call window follows a switch that you make
on the phone's own call screen.

Second, the daemon has little to do in the normal case. It adds a connection
only if one is still missing a few seconds after the streams appear, and it
leaves a direction alone that the session manager connected somewhere else,
for example to a headset. It does not change the default speakers or
microphone.

Third, **the desktop cannot pull the audio to itself.** PipeWire opens the
audio link only when a stream starts, and there is no stream without the link.
Moving a call to the desktop always has to be done by the phone. The desktop
can only push audio away: switching the phone's Bluetooth card off for a
moment closes the link, and Android falls back to the earpiece.

## Why switching audio needs an app-op

Since the phone has to open the link, the Tether app on the phone must be able
to tell Android "route this call to Bluetooth", "to the earpiece" or "to the
loudspeaker". Android reserves that for the in-call service of a dialler or
call-companion app. The ordinary audio interfaces affect only an app's own
sound, not a cellular call, and the direct Bluetooth call that would connect
the audio is restricted to system apps.

Tether ships such an in-call service. On the phone it was tested with, Android
16 binds the service only when the app holds the app-op
`MANAGE_ONGOING_CALLS`. Holding the normal call-companion permission was not
enough, and neither was registering the app as a call companion through
Telecom's shell command. The app-op cannot be requested with a permission
dialog; it is granted once over adb. That makes audio switching an
[enhanced-tier](privilege-tiers.md) feature in the narrow sense: it needs one
command, not the running helper.

Without the grant, the feature degrades instead of failing:

- Android still routes a call to the desktop by itself when the desktop is the
  connected hands-free device, so answering on the desktop usually works.
- **Phone** works from the desktop, through the "push away" path above.
- **PC** and **Speaker** report a readable reason, and you can still choose the
  desktop on the phone's call screen.

## Why echo cancellation runs the way it does

A laptop is a poor speakerphone. Its speakers play the caller's voice a few
centimetres from its microphone, so the caller's voice goes straight back to
the caller. A real hands-free unit announces that it cancels echo; PipeWire's
hands-free role does not. The phone and the mobile network therefore treat
the returning voice as echo and suppress the desktop's side of the call
whenever the far end makes sound. In the first test the caller heard roughly
two thirds of the speech, with gaps.

The fix is PipeWire's echo-cancel module with the WebRTC canceller on the
microphone path. Three details of how Tether runs it are deliberate:

- **Only when the call uses the default speakers and microphone.** A headset
  does not have the problem, so the daemon leaves it alone.
- **In monitor mode.** The obvious layout creates a virtual speaker and a
  virtual microphone and moves both directions of the call onto them. That
  removed the echo, but one side dropped out intermittently. In monitor mode
  the caller's voice stays connected to the real speakers; the canceller
  listens to what the speakers play as its reference, and only the microphone
  side moves to a cancelled source. Both directions were clear.
- **In a child process.** Monitor mode cannot be reached through the usual
  module-loading command, and a module loaded by a short-lived tool dies with
  it. The daemon therefore starts a small PipeWire process with its own
  configuration for the duration of the calls and stops it afterwards.

The cost is a gap at the start. The daemon waits for WirePlumber's own linking
to settle before it starts the canceller, so the first seconds of a call on
the desktop run without cancellation. The same happens for about a second each
time the audio moves back to the desktop mid-call.

## Why there is no in-call keypad

Touch tones (DTMF) are how you answer "press 1 for …" menus and enter PIN
codes. Android lets only the phone's default dialler send them into a call.
The interfaces a normal app may use cover answering, ending, placing and
silencing calls, but not tones.

Tether shows a keypad button in the in-call window that explains this instead
of a keypad that does not work. For menus and PIN codes, use the keypad on the
phone. Phone Link has the same gap on many phones.

Conference calls (merge and swap) and video calls are out of scope as well.

## Alternatives that were rejected

**oFono as the hands-free backend.** oFono is a telephony service that can
take over the hands-free profile from PipeWire. It replaces PipeWire's native
headset support, runs as a system service and is fragile. With PipeWire's own
role there is no new system service, and earbuds and other headsets keep
their behaviour.

**hsphfpd.** A separate hands-free daemon that PipeWire once supported. It is
abandoned.

**An own hands-free implementation.** Tether could register its own Bluetooth
profile, open the audio sockets and run the wideband codec itself. That was
estimated at four to six weeks, followed by a long tail of adapter and kernel
differences. It remains the fallback if PipeWire's native role proves unusable
on common hardware.

**Call control through PipeWire as well.** PipeWire 1.0.5, which the Ubuntu
24.04 family ships, has no call-control interface; PipeWire 1.4 and later add
a telephony interface on D-Bus. Control over Tether works on every supported
distribution and does not depend on Bluetooth being up. The newer PipeWire
interface may later replace parts of the audio routing.

## Trade-offs that remain

- **One verified set-up.** Call audio was developed and verified on one
  desktop, one Bluetooth adapter and one phone. Other adapters and phones are
  untested.
- **Codec.** Wideband speech (mSBC) depends on the adapter. Without it the
  call falls back to narrowband.
- **Other headsets.** The phone may prefer earbuds that are connected at the
  same time. Android decides, not Tether.
- **Ringtones.** With in-band ringing the phone opens the audio link while
  the call still rings, so its ringtone can play on the desktop next to the
  desktop's own.
- **Residual noise.** Occasional short static-like noises during calls on the
  desktop are a known, undiagnosed issue.

The [changelog](../reference/changelog.md) lists the known limitations of each
release.
