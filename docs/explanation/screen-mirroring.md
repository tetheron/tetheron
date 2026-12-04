# About screen mirroring, app windows and the webcam

This page describes how the phone's screen, single phone apps, the phone's
audio and its camera reach the desktop, and why the parts are built the way
they are. For the steps, see
[Mirror the screen and open phone apps](../how-to/mirror-screen-and-apps.md)
and [Use the phone as a webcam](../how-to/use-phone-as-webcam.md).

All four features belong to the enhanced tier: the work on the phone is done
by the shell helper, a program that the daemon starts through adb.
[About privilege tiers and adb](privilege-tiers.md) explains the helper and
why it is needed. The decisions behind this page are
[ADR-0017](../adr/0017-shell-helper.md),
[ADR-0018](../adr/0018-mirror-media-pipeline.md) and
[ADR-0019](../adr/0019-phone-as-webcam.md). The webcam is planned for
release 0.5.0.

## The parts

```text
 phone                                   desktop
┌─────────────────────────┐            ┌─────────────────────────────────┐
│ shell helper            │  control   │ tetherd                         │
│                         │◄──────────►│  starts and supervises helper   │
│  display ─► encoder ────┼──video────►│──► fd ──► Tether app: window    │
│  input injector ◄───────┼──input─────│◄── fd ◄── mouse and keyboard    │
│  audio capture ─► Opus ─┼──audio────►│  decode ─► desktop sound server │
│  camera ─► encoder ─────┼──video────►│  decode ─► virtual camera       │
└─────────────────────────┘ adb tunnel └─────────────────────────────────┘
```

The helper keeps one control connection to the daemon and opens a separate
connection for every stream: one per phone screen or app window, one for
audio, one for the camera. All of them run through the adb tunnel, over USB
or Wi-Fi, and each must present the one-time token of this helper start.

## Capture and encoding on the phone

For the phone screen, the helper asks Android for a display that mirrors the
main one and hands it the input surface of a hardware video encoder. Android
composes the screen straight into the encoder; the helper never touches
pixels. The codec is H.264, at 8 Mbit/s unless the desktop asks for something
else, and at the phone's own resolution unless a maximum size is set.

When the phone rotates, the screen has a new shape. The helper restarts the
encoder and announces the new size before the first new frame, and the
window on the desktop resizes to match.

Two options ride along with a mirror. *Screen off* switches the phone's
panel off while the picture continues on the desktop. The helper restores
the panel when the last window that asked for it closes; if the helper is
killed, a small detached process on the phone restores it instead, so the
phone is not left dark. *Stay awake* keeps the phone from going to sleep
while it is mirrored.

Screens that an app marks as protected are composed as black by Android
itself. The helper cannot change that.

## Virtual displays for app windows

An app window is not a cropped view of the phone's screen. For each app
window the helper creates a new display on the phone, with the size of the
window, starts the app on it and mirrors that display. The phone's own
screen is free for something else, and several apps can run side by side,
each on its display. The limit is eight windows per phone.

The display follows the window. When you resize the window, the desktop
waits until the size has settled and then asks the helper to resize the
display. The app is laid out again as it would be on a phone or tablet of
that size. The density is chosen so that one Android layout unit is one
desktop pixel, which keeps text about as large as on the desktop.

Such a display has no status bar and no navigation bar, and the phone's
on-screen keyboard is kept away from it: the desktop keyboard types. The
window on the desktop therefore supplies its own Back button.

The display lives exactly as long as the stream. Closing the window destroys
the display and what was on it; there is no option yet to move the app to the
phone's screen instead. In the other direction, the helper notices when no
app is visible on the display any more, for example because you closed it in
the phone's Recents, and ends the stream; the window then closes.

## The stream

The control connection carries small request and answer messages: start a
mirror, change its bitrate, the mirror ended. The streams carry the bulk
data in a simple record format: a kind, a length and a payload.

A video stream begins with a description of what follows (size, rotation,
codec), then the encoder's configuration, then a key frame, then frames as
the encoder produces them. After a rotation or a resize the same sequence
starts again on the same connection. In the other direction, on the same
connection, travel the input events for that display.

For the phone screen and app windows, the daemon does not sit in the path.
It sets the stream up and then passes its end of the connection to the
Tether app as a file descriptor. Video goes from the helper to the window,
and input from the window to the helper, without a detour through the
daemon or the D-Bus. The details are in the
[Wire protocol](../reference/protocol.md) reference.

## Decoding and display on the desktop

The window decodes with GStreamer. The pipeline is short: the frames from
the connection are parsed, decoded, and handed to a sink that draws into a
GTK widget through OpenGL.

The decoder is chosen when the stream starts. Hardware decoders come first
(VA-API, then NVIDIA, then V4L2 stateless decoders), software decoders
after them. If a decoder fails while running, the window drops it, takes the
next one and asks the phone for a new key frame. A switch in the preferences
skips the hardware decoders for machines where they misbehave.

GStreamer was chosen because it is packaged on every target distribution
and finds the hardware decoder by itself. Linking against ffmpeg directly
was rejected because its library versions differ between the distributions
that one `.deb` has to serve. The GTK sink is linked into the Tether app
statically, because it is packaged on only one of the three target
distributions.

The pipeline is tuned to show the newest picture, not every picture:

- It does not synchronise to timestamps. A frame is shown when it is
  decoded.
- Between decoder and sink there is room for one frame. A newer frame
  replaces an older one that has not been drawn.
- If encoded frames pile up in front of the decoder for more than a moment,
  the window throws the backlog away and asks for a key frame, instead of
  showing an ever older picture.

## Input injection

The window translates what you do into four kinds of events: touches, keys,
scrolling and text.

The mouse acts as one finger. The window maps the pointer position into the
coordinates of the video frame, taking the bars into account that appear
when window and picture have different shapes. Each event also names the
frame size it refers to. The helper scales the position to the real display
and discards events that refer to a frame size from before a rotation, so a
click never lands in the wrong place after the screen has turned.

Keys take one of two routes. Characters go through the desktop's input
method first, so that dead keys, compose sequences and input methods for
other scripts work, and arrive on the phone as finished text. Keys with
`Ctrl` or `Alt`, and keys that produce no character, are sent as Android key
presses with their modifiers, so that shortcuts inside Android apps behave
as on a keyboard plugged into the phone. If a character has no key on
Android's virtual keyboard, the helper pastes it and then puts the previous
clipboard content back.

On the phone, the helper injects these events into the right display with
the rights of the shell user.

Pointer motion is limited to about 125 events per second, and everything
that is held down is released when the window loses focus or the screen
rotates, so that no finger stays "stuck" on the phone.

## Audio capture

Phone audio is independent of the windows. The helper captures what the
phone plays, encodes it as Opus in packets of 20 ms and sends it on its own
connection. The daemon, not the Tether app, decodes and plays it, so the
sound continues when no window is open. It appears in the desktop's mixer as
a stream of its own.

Android offers the shell more than one way to capture, and they differ in
what the phone itself still plays:

| Source | What is captured | The phone itself |
|---|---|---|
| `output` | everything | silent |
| `playback` | media, games, navigation and similar; not ringtones, alarms, notification sounds or calls | silent for what is captured |
| `playback_dup` | as `playback` | keeps playing too |

The helper reports which of these work on the phone, and the daemon takes
the first available one in that order unless configured otherwise.

Capture stops while a call exists on the phone and resumes afterwards. Call
audio travels over Bluetooth by a different route (see
[Calls and call audio](calls-and-audio.md)), and the two must not compete.

## The webcam, and why it needs a kernel module

For the webcam the helper opens the phone's camera and, as with the screen,
lets it render straight into a video encoder. No app is visible on the
phone and no notification is shown; the phone's own camera indicator is the
sign that the camera is on.

The hard part is on the desktop. Video call apps and the default browser
builds on the target distributions list cameras from one source only: the
kernel's video device interface, V4L2. A camera offered through PipeWire
would need no special rights, but those apps do not show it. A V4L2 device
without hardware behind it exists only through the kernel module
`v4l2loopback`, which is not part of the standard kernel, and loading a
kernel module needs administrator rights.

Tether therefore takes this route, and keeps the privileged part small and
explicit:

- The module is not installed with Tether and never loaded silently. Loading
  it from the package's install script was rejected: it would surprise
  people who never use the webcam, and fail noisily under Secure Boot.
- The daemon itself has no administrator rights. Creating the device is done
  by one small script with a fixed set of three actions, started through the
  system's authorisation prompt.
- Tether can explain two failures but not repair them: a module that no
  longer builds after a kernel update, and Secure Boot refusing a module
  whose signing key is not enrolled.

The daemon owns the device. It decodes the camera stream, rotates and flips
the picture as you set it, scales it into a fixed frame and writes it to the
device. The format of the device never changes while the daemon holds it:
changing camera, rotating or a short interruption only changes the picture
inside the frame, with black bars or black frames where needed. A call app
never sees the format change under it.

Orientation is a setting, not something the phone detects. The helper does
not track how the phone is held; rotating on the phone would have needed
more hidden parts of Android for something the desktop does in one step.

The webcam is a switch, not something that starts when a call app opens the
camera. The module version on the target distributions does not tell Tether
when an app starts reading. Two consequences follow. The phone's camera is
on for as long as the switch is on. And because the device is created so
that apps see it only while it is fed, the switch must be on before the call
app looks for cameras.

The shell user has a low priority for the camera. Any app on the phone that
opens the camera takes it away, and the webcam picture stops until that app
lets go.

## Latency

The design aims at a delay of no more than about a tenth of a second
between the phone's screen and the window. scrcpy reports 35 to 70 ms with
the same approach of an encoder on the phone and a stream through adb.
Tether's own delay has not been measured yet.

What works towards a short delay:

- The encoder is fed directly by the display or the camera; nothing is
  copied on the phone.
- Video and input for windows bypass the daemon.
- The desktop shows frames as they arrive and drops late ones.
- Hardware decoding is used where the system has it.

What works against it:

- All streams of one phone share the single adb connection, so a burst on
  one stream can hold up the others.
- Software decoding adds delay on machines without a usable hardware
  decoder.
- The first start of a hardware decoder can be slow. On the test machine
  the first start of the NVIDIA decoder took 2 to 9 seconds under load;
  later starts were fast.
- Audio is buffered for a few hundredths of a second on the desktop to
  avoid crackling. Audio and video are not synchronised with each other.

## Known limits

- Tested on one phone (Samsung Galaxy A55, One UI) and one desktop (X11,
  NVIDIA). Wayland and VA-API decoders are untested.
- The **Apps** tab, pinning and phone audio playback passed automated and
  helper-level tests but have not yet been tested by hand from the app.
  Physical rotation of the mirrored screen has not been checked by hand
  either.
- Protected screens are black.
- Closing an app window closes the app on that display.
- The helper depends on hidden parts of Android that change between
  releases. A feature can disappear after a phone update until Tether
  follows; the helper's probing keeps the other features working.
- For the webcam: the administrator prompt from the installed service,
  creating the device at every start, a locked phone and the phone's camera
  privacy switch have not been tested.
- Multi-touch from a touchscreen on the desktop is implemented but untested.
