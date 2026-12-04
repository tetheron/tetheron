# Platform findings

Behaviours of Android, OEM skins, PipeWire, adb and GStreamer that were found
by testing on real hardware, and what the code does about each. They are not
documented by the platforms, or differ from the documentation. Code must not
regress on them: check this page before you change the code named in an
entry, and add an entry when you find a new one.

Each entry states the finding, where it was observed, what the code does,
and where the details are recorded. "Observed on" names the only
configuration on which the finding was checked; other phones and desktops
may differ.

Unless an entry says otherwise, the set-up was:

| Part | Version |
|---|---|
| Phone | Galaxy A55, One UI 8.5 (Android 16); Android 17 from Milestone 4.3 on |
| Desktop | Linux Mint 22 (Ubuntu 24.04 base), Cinnamon on X11 |
| Audio | PipeWire 1.0.5, WirePlumber 0.4.17 |
| adb | 35.0.0 |
| Video decoder | `nvh264dec` (no VA-API decoder on the test machine) |

## TLS and pairing

### AndroidKeyStore TLS keys need `DIGEST_NONE`

- **Finding:** Conscrypt signs the TLS 1.3 `CertificateVerify` message with
  a digest it has already computed. A key in AndroidKeyStore that does not
  allow `DIGEST_NONE` fails the handshake.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16); Tether 0.1.0.
- **What the code does:** the identity key is created with `DIGEST_NONE`
  and `DIGEST_SHA256`.
  A key that is known to lack it is regenerated; a transient KeyStore error
  does not trigger regeneration.
  `android/app/src/main/java/org/tether/android/core/identity/Identity.kt`.
- **See:** [roadmap](../roadmap.md), "Milestone 1 status".

### The phone's TLS listener runs whenever the app is visible

- **Finding:** before pairing nothing is trusted, so the foreground service
  is not running. A desktop that dials the phone to pair finds no listener
  unless the app starts one.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16); Tether 0.1.0.
- **What the code does:** the service, and with it the listener on port
  7360, starts when the app comes to the foreground. UDP beacons are sent
  only while the app is visible.
  `android/app/src/main/java/org/tether/android/TetherApp.kt`.
- **See:** [roadmap](../roadmap.md), "Milestone 1 status".

### Stale trust must not cause a reconnect loop

- **Finding:** unpairing while the peer was offline left the peer believing
  it was still paired. It reconnected every second and both user interfaces
  flickered.
- **Observed on:** Galaxy A55 with the desktop daemon; Tether 0.1.0.
- **What the code does:** restricted frames on an unpaired session are
  ignored and answered with one `Unpair`. A pending `Unpair` is delivered on
  the next contact. `Unpair` is allowed on unpaired sessions. The phone
  applies real backoff when a session dies right after `Hello`.
- **See:** [wire protocol](../reference/protocol.md), "Stale trust";
  [ADR-0012](../adr/0012-disconnect-hold.md); the test
  `desktop/crates/tether-core/tests/disconnect_hold.rs`.

### The QR code carries only real LAN addresses

- **Finding:** a desktop with container or virtual machine bridges
  (`docker0`, `br-*`, `veth*`, `virbr*`, `lxc*`) put addresses into the
  pairing URI that the phone cannot reach.
- **Observed on:** the Linux desktop; Tether 0.1.0.
- **What the code does:** those interfaces are filtered out when the
  desktop lists its addresses.
  `desktop/crates/tether-core/src/discovery/mod.rs`.
- **See:** [roadmap](../roadmap.md), "Milestone 1 status".

### Desktop app pages re-bind when the daemon restarts

- **Finding:** when the daemon restarted while the app was open, the app
  rebuilt its device objects but its pages stayed bound to the old ones:
  no Disconnect or Unpair buttons, no pairing code.
- **Observed on:** the Linux desktop; Tether 0.1.0.
- **What the code does:** a page re-binds when the device object instance
  changes (`desktop/crates/tether-gtk/`).
- **See:** [roadmap](../roadmap.md), "Milestone 1 status".

## Android background and permissions

### No self-managed companion association for sideloaded apps on One UI

- **Finding:** `REQUEST_COMPANION_SELF_MANAGED` is `signature|privileged`
  on One UI 8.5. A sideloaded app cannot create a self-managed
  CompanionDeviceManager association.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16).
- **What the code does:** the companion step is optional. The app checks
  whether it holds the permission before it offers the step, and works
  without the association.
  `android/app/src/main/java/org/tether/android/ui/onboarding/CdmScreen.kt`.
- **See:** [ADR-0005](../adr/0005-android-background-model.md),
  [ADR-0007](../adr/0007-privilege-tiers.md).

### One UI logs clipboard denials with different wording

- **Finding:** background clipboard sync watches the log for the line the
  clipboard service writes when it refuses access. AOSP writes
  `Denied clipboard access to <pkg>`; Android 14 and later and One UI write
  `Denying clipboard access to <pkg>,`.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16); Tether 0.2.0.
- **What the code does:** it matches `clipboard access to <pkg>`, which is
  common to both.
  `android/app/src/main/java/org/tether/android/features/misc/ClipboardFeature.kt`.
- **See:** [ADR-0013](../adr/0013-desktop-data-layer-m2.md), amendment.

## Messages and photos

### SMS and MMS changes are not notified on `content://mms-sms/`

- **Finding:** the platform does not notify observers of
  `content://mms-sms/` when an SMS changes. Live updates never fired.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16); Tether 0.2.0.
- **What the code does:** the phone registers its observer on
  `content://sms` and `content://mms` as well.
  `android/app/src/main/java/org/tether/android/features/messages/MessagesFeature.kt`.
- **See:** [roadmap](../roadmap.md), "Milestone 2 status".

### The media provider may refuse to delete a photo

- **Finding:** some OEM media providers refuse a delete from another app
  even when the app has all-files access.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16); Tether 0.2.0.
- **What the code does:** it falls back to deleting the file and asking the
  media scanner to rescan the path.
  `android/app/src/main/java/org/tether/android/features/photos/PhotosRepository.kt`.
- **See:** [roadmap](../roadmap.md), "Milestone 2 status".

## Calls and audio

### PipeWire exposes a phone's call audio as streams, only while SCO is open

- **Finding:** when the remote device is a phone (the PC is the hands-free
  unit), PipeWire creates the HFP nodes with `media.class`
  `Stream/Output/Audio` (the caller's voice) and `Stream/Input/Audio` (the
  microphone path), not `Audio/Source` and `Audio/Sink`. They exist only
  while the phone holds the SCO link open, and WirePlumber links them to the
  default devices by itself. Selecting a card profile does not create them.
  The PC can close SCO by switching the card profile to `off`; it cannot
  open it.
- **Observed on:** PipeWire 1.0.5, WirePlumber 0.4.17, mSBC; Galaxy A55,
  One UI 8.5 (Android 16); Tether 0.3.0.
- **What the code does:** "the HFP nodes exist" is the signal for "call
  audio is on the PC". The daemon polls the graph once a second during a
  call. To move audio to the PC it asks the phone (`ROUTE`); to move it
  away when the phone refuses, it switches the card profile off and
  restores it shortly afterwards. Test fixtures use the classes and port
  names of a real graph. `desktop/crates/tetherd/src/pipewire.rs`,
  `src/features/audio.rs`.
- **See:** [call audio spike](../notes/2026-11-15-call-audio-spike.md),
  finding 1; [ADR-0015](../adr/0015-calls-and-hfp-audio.md), amendment.

### Telecom binds the in-call service only with the app-op `MANAGE_ONGOING_CALLS`

- **Finding:** without a bound `InCallService` an app cannot route call
  audio. Holding `CALL_COMPANION_APP` does not bind the service, and
  `telecom add-or-remove-call-companion-app` exits with 0 and has no
  effect. The app-op `MANAGE_ONGOING_CALLS`, allowed over adb, binds it; the
  permission must also be declared in the manifest.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16); Tether 0.3.0.
- **What the code does:** the manifest declares the permission; the grant
  is one of the adb grants of the enhanced set-up. Without it, `ROUTE`
  commands answer `route_unsupported` and the desktop falls back to closing
  SCO. `android/app/src/main/java/org/tether/android/features/calls/TetherInCallService.kt`,
  `android/app/src/main/AndroidManifest.xml`.
- **See:** [call audio spike](../notes/2026-11-15-call-audio-spike.md),
  finding 2; [Android permissions and grants](../reference/android-permissions.md).

### Echo cancellation runs in monitor mode

- **Finding:** on laptop speakers the caller's voice returns through the
  microphone and the phone suppresses the uplink, so the caller loses words.
  Routing both call directions through a virtual sink and source removed
  the echo but caused drop-outs. Monitor mode (`monitor.mode = true`: the
  canceller reads the real sink's monitor, only the microphone side moves)
  was clear in both directions. Monitor mode cannot be set through
  pipewire-pulse's `module-echo-cancel`, and a module loaded with `pw-cli`
  dies with `pw-cli`.
- **Observed on:** PipeWire 1.0.5, WirePlumber 0.4.17; Tether 0.3.0.
- **What the code does:** the daemon writes a configuration file to
  `$XDG_RUNTIME_DIR/tether-echo-cancel.conf` and runs `pipewire -c <conf>`
  as a child for the duration of the calls, only when the call uses the
  default sink and source. It points the phone's microphone node at the
  cancelled source with `pw-metadata`, and does not add links to the raw
  microphone while the canceller owns the routing. Configuration key
  `call_echo_cancel`. `desktop/crates/tetherd/src/features/audio.rs`.
- **See:** [call audio spike](../notes/2026-11-15-call-audio-spike.md),
  finding 3.

### `pw-dump` can print two JSON arrays

- **Finding:** `pw-dump` prints a second array when the graph changes while
  it runs.
- **Observed on:** PipeWire 1.0.5.
- **What the code does:** it parses the first JSON value only.
  `desktop/crates/tetherd/src/pipewire.rs`.
- **See:** [call audio spike](../notes/2026-11-15-call-audio-spike.md),
  "Process lessons".

### A small quantum makes call audio worse

- **Finding:** forcing a small quantum (`clock.force-quantum 256`) to cure
  `out of buffers` messages on the microphone path increased them. Kernel
  messages about corrupted SCO packets did not coincide with bad audio.
- **Observed on:** PipeWire 1.0.5, mSBC.
- **What the code does:** it leaves the quantum and the codec alone.
- **See:** [call audio spike](../notes/2026-11-15-call-audio-spike.md),
  finding 4.

## adb and the enhanced tier

### Wireless debugging changes its port on every toggle

- **Finding:** Wireless debugging keeps its mDNS instance name and changes
  its port each time it is switched on. An mDNS browse that is already
  running does not report the new port.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16); Tether 0.4.0.
- **What the code does:** it resolves the instance again before every
  `adb connect`. `desktop/crates/tetherd/src/features/enhance.rs`.
- **See:** [ADR-0016](../adr/0016-adb-integration.md).

### One UI switches Wireless debugging back off on a network that was not allowed

- **Finding:** when the current Wi-Fi network was not allowed for Wireless
  debugging by the user, One UI sets `adb_wifi_enabled` straight back to
  off after an app switches it on.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16); Tether 0.4.0.
- **What the code does:** the automatic re-arm is tried once per session,
  never in a loop. `desktop/crates/tetherd/src/features/enhance.rs`.
- **See:** [ADR-0016](../adr/0016-adb-integration.md);
  [Set up the enhanced tier](../how-to/set-up-enhanced-tier.md).

### `adb pair` and `adb connect` exit with 0 on failure

- **Finding:** `adb connect`, and `adb pair` before 34.0.5, report failure
  only in their output.
- **Observed on:** adb 35.0.0.
- **What the code does:** one command runner parses the output and does not
  trust exit codes. Its tests use captured output.
  `desktop/crates/tetherd/src/adb.rs`.
- **See:** [ADR-0016](../adr/0016-adb-integration.md).

### adb's own mDNS does not work in distribution builds

- **Finding:** the mDNS discovery built into adb is unusable in the adb
  packages of the distributions.
- **Observed on:** adb 35.0.0 from the distribution.
- **What the code does:** the daemon starts adb with `ADB_MDNS=0` and
  browses `_adb-tls-pairing._tcp` and `_adb-tls-connect._tcp` through
  Avahi. `desktop/crates/tetherd/src/adb.rs`,
  `desktop/crates/tether-core/src/discovery/avahi.rs`.
- **See:** [ADR-0016](../adr/0016-adb-integration.md).

### The helper's token goes over stdin, never in the arguments

- **Finding:** process arguments on the phone are visible to other
  processes through `ps`.
- **What the code does:** the daemon writes the one-time token as the first
  line of the helper's stdin. `desktop/crates/tetherd/src/shell.rs`,
  `android/app/src/main/java/org/tether/shell/Main.kt`.
- **See:** [ADR-0016](../adr/0016-adb-integration.md),
  [ADR-0017](../adr/0017-shell-helper.md).

### `uiautomator dump --display-id` ignores the display on One UI

- **Finding:** the command dumps the main screen whatever display is
  named. In a test it captured private content from the phone's own screen.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16).
- **What the code does:** the option was removed from
  `android/tools/helper_test.py`. Tests never capture, dump or screenshot
  the phone's main display; they use a virtual display that the test
  created.
- **See:** [Milestone 4 session notes](../notes/2026-11-15-m4-session-notes.md),
  "Rules for device tests"; [Test your changes](testing.md).

### All helper abilities work on Android 16 without a fallback

- **Finding:** all ten abilities of the shell helper were available.
  Typing into virtual displays was reliable (15 of 15 keys, 15 of 15 text
  entries); the typing problem reported for Android 16 as scrcpy issue
  6909 did not reproduce.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16); Tether 0.4.0.
- **What the code does:** abilities are probed at every helper start and
  reported in `ShellHello`; the desktop offers only what was probed. The
  paste fallback for text input is kept.
- **See:** [ADR-0017](../adr/0017-shell-helper.md);
  [Milestone 4 session notes](../notes/2026-11-15-m4-session-notes.md).

### USB debugging authorisation can flip to "unauthorized"

- **Finding:** after replugging the cable or toggling debugging, the phone
  reported `unauthorized` until the prompt was accepted again with
  **Always allow from this computer**.
- **Observed on:** Galaxy A55, One UI 8.5 (Android 16).
- **What the code does:** the daemon tracks the adb device state,
  including `unauthorized`. `desktop/crates/tetherd/src/adb.rs`.
- **See:** [Milestone 4 session notes](../notes/2026-11-15-m4-session-notes.md),
  "Things to know".

### A Wireless debugging pairing can stop working after a system update

- **Finding:** a pairing made under Android 16 no longer connected after
  the phone was updated to Android 17. The update is the probable cause.
  Pairing again fixed it.
- **Observed on:** Galaxy A55, Android 16 to Android 17.
- **What the code does:** nothing automatic; the set-up wizard pairs
  again.
- **See:** [roadmap](../roadmap.md), "Milestone 4 phasing and status".

## Mirroring and webcam

### The first decoder start with `nvh264dec` is slow

- **Finding:** the first start of a GStreamer pipeline with `nvh264dec`
  takes 2 to 9 s under load. Later starts are fast.
- **Observed on:** NVIDIA GPU, GStreamer from Ubuntu 24.04; Tether 0.4.0.
- **What the code does:** the mirror window shows the picture when the
  first frame arrives. Do not treat a slow first start as a failure, in
  code or in tests. `desktop/crates/tether-gtk/src/mirror/`.
- **See:** [ADR-0018](../adr/0018-mirror-media-pipeline.md).

### Call apps list V4L2 devices only

- **Finding:** video call apps and the default browser builds on Linux
  Mint 22 and Ubuntu 24.04 list V4L2 devices. They do not show PipeWire
  camera nodes unless the user changes browser settings.
- **What the code does:** the webcam is a `v4l2loopback` device fed by the
  daemon, not a PipeWire node.
- **See:** [ADR-0019](../adr/0019-phone-as-webcam.md).

### v4l2loopback 0.12.7 has no control device and no client-usage event

- **Finding:** the version in Ubuntu 24.04 and Linux Mint 22 has no
  `v4l2loopback-ctl add` (0.13 and later only), so a module that is already
  loaded without Tether's device cannot be extended. It also cannot tell
  the daemon that an app opened the device.
- **Observed on:** v4l2loopback 0.12.7.
- **What the code does:** the set-up script stops with an instruction to
  unload the module in that case. The webcam is a switch that the user
  turns on, not started on demand.
  `desktop/packaging/webcam/tether-webcam-setup`,
  `desktop/crates/tetherd/src/webcam_setup.rs`.
- **See:** [ADR-0019](../adr/0019-phone-as-webcam.md).

### `v4l2sink` rejects caps without the device's colorimetry

- **Finding:** `v4l2sink` does not accept output caps that lack the
  colorimetry the loopback device reports.
- **Observed on:** GStreamer from Ubuntu 24.04, v4l2loopback 0.12.7.
- **What the code does:** the daemon queries the sink pad once and takes
  the output caps from it. `desktop/crates/tetherd/src/webcam.rs`.
- **See:** [ADR-0019](../adr/0019-phone-as-webcam.md).

### With `exclusive_caps=1` the device is listed only while it is fed

- **Finding:** apps list the virtual camera only while a producer writes to
  it, and a consumer must never see the format change.
- **What the code does:** an output stage holds the device open for as long
  as the switch is on and is fed black frames whenever no capture runs.
  Each capture gets its own decode stage. The device format is fixed;
  rotation, flip and a camera switch change the picture inside that frame.
  `desktop/crates/tetherd/src/webcam.rs`.
- **See:** [ADR-0019](../adr/0019-phone-as-webcam.md).

### `pkexec` cannot gain privileges from the packaged service

- **Finding:** the systemd user unit sets `NoNewPrivileges=yes`, so a
  setuid `pkexec` started by the daemon cannot become root.
- **What the code does:** when the daemon runs with that flag it starts
  `pkexec` through `systemd-run --user`. This path was not yet verified
  from the installed package.
  `desktop/crates/tetherd/src/webcam_setup.rs`,
  `desktop/packaging/systemd/tetherd.service`.
- **See:** [roadmap](../roadmap.md), "Milestone 4 phasing and status".

### The shell user can open the camera, with one Android 16 change

- **Finding:** the shell user holds `android.permission.CAMERA` and can
  open Camera2 without a visible activity or a foreground service. On
  Android 16 reading the camera characteristics goes through
  `ActivityManager`, which needs a patched context.
- **Observed on:** Galaxy A55, Android 17; start to first key frame 0.84
  to 1.47 s.
- **What the code does:** the helper creates `CameraManager` through its
  hidden constructor on the fake context and patches the `ActivityManager`
  context. `android/app/src/main/java/org/tether/shell/CameraCapture.kt`,
  `FakeContext.kt`.
- **See:** [ADR-0019](../adr/0019-phone-as-webcam.md);
  [Milestone 4 research: shell helper](../notes/m4-research-shell-helper.md),
  section 8.

### Another camera client takes the camera away

- **Finding:** when another app on the phone opens the camera, the helper's
  capture is disconnected.
- **Observed on:** Galaxy A55, Android 17.
- **What the code does:** the helper reports `CameraEnded` with the reason
  `camera_disconnected`; the device on the desktop stays open and shows
  black frames.
- **See:** [wire protocol](../reference/protocol.md), "Phone as webcam".

### Not yet known

These behaviours were not tested when this page was written. Treat code
that depends on them as unverified.

| Area | Open question |
|---|---|
| Webcam | the camera while the phone is locked or the screen is off; the camera privacy switch (`camera_disabled`); the `persist` and `remove` actions of the set-up script |
| Enhanced tier | re-arm of Wireless debugging after a phone reboot; Samsung Auto Blocker; physical rotation of a whole-screen mirror; measured mirror latency |
| Desktop | Wayland sessions (window class of pinned apps, dmabuf path); VA-API decoders |
| Calls | the `MANAGE_ONGOING_CALLS` grant after a phone reboot; adapters and phones other than the one tested |

The current list is kept in the [roadmap](../roadmap.md).
