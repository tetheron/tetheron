# Changelog

All notable changes to Tether are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/) (pre-1.0: a minor bump marks a
major feature release and may change the wire protocol additively).

## [0.3.0] - 2026-11-15

Milestone 3: calls. Protocol v1, additive (new capabilities `calls`,
`calls.dial`, `calllog`, `bluetooth`; older peers keep their feature set).

### Added
- **Calls**: incoming-call banner and notification with Answer and Decline,
  ringtone on the PC, in-call window with timer, mute and hang up, dialling
  from the desktop (dual-SIM aware), missed-call notifications with Call back.
  Desktop media players pause while a call rings or is in progress.
- **Call log**: synced from the phone with contact names, Calls tab with a
  missed-call badge.
- **Call audio on the PC** over Bluetooth hands-free (ADR-0015): guided
  Bluetooth pairing from the Calls tab, two-way call audio through the PC's
  speakers and microphone, with echo cancellation (PipeWire's WebRTC
  canceller) when no headset is used.
- **Audio switching** between this PC, the phone and the phone's loudspeaker
  from the in-call window; the selection follows switches made on the phone.
  Needs a one-time adb grant on the phone (see the release notes); without
  it only "Phone" works from the desktop.
- `tether-cli` commands for calls, the call log and Bluetooth.
- Config keys `call_audio_on_pc`, `call_echo_cancel`, `call_ringtone`,
  `pause_media_on_call`.

### Known limitations
- Call audio is verified on one setup (PipeWire 1.0.5 / WirePlumber 0.4.17,
  Realtek RTL8852BU, Galaxy A55 on Android 16). Occasional short static-like
  noises can occur during PC calls; under investigation.
- Echo cancellation starts a few seconds into a PC call.
- The PC cannot take the call audio by itself; "This PC" asks the phone to
  switch and therefore needs the adb grant, or a tap on the phone.
- With in-band ringing the phone's ringtone may play on the PC next to the
  PC's own.
- No in-call DTMF keypad, conference merge/swap or video calls.
- Untested: GNOME Wayland session.

## [0.2.0] - 2026-11-11

Milestone 2: messages and everyday sync. Protocol v1, additive (new
capabilities; 0.1.x peers keep working with the M1 feature set).

### Added
- **Messages**: SMS/MMS thread list and conversations synced from the phone
  into a per-device SQLite cache, live updates for sent and received messages,
  send SMS and MMS with attachments (dual-SIM aware), contact names and photos,
  desktop notifications with reply, search, desktop-local read state.
- **Contacts**: vCard delta sync with photos.
- **Media**: now-playing card with album art, playback controls and seek; an
  MPRIS player per phone so desktop media keys and applets control the phone;
  phone volume control.
- **Phone status and controls**: SIM carrier and signal, Wi-Fi, airplane mode,
  Do Not Disturb toggle, find-my-phone ring.
- **Clipboard**: automatic two-way sync. Phone to desktop in the background
  needs two one-time adb grants (see the release notes); the daemon sets and
  watches the desktop clipboard when the app is closed (X11).
- **Files**: send files both ways (drag and drop, file chooser, Android share
  sheet), progress and cancel, received files in `~/Downloads/Tether` and
  `Download/Tether`.
- **Photos**: gallery with lazy thumbnails, filters, open, save, copy,
  drag-out and delete (no phone prompt with all-files access).
- Secondary TLS streams for bulk data (ADR-0014).
- `tether-cli` commands for every feature; `confirm --yes`.
- Desktop notification for incoming pair requests.

### Changed
- **Disconnect** now holds on both sides until the user reconnects instead of
  the phone redialling immediately (ADR-0012).
- Android release builds are signed with the project release key.

### Fixed
- Pairing no longer fails when both sides dial each other at once.
- Reconnect backoff after a session dies right after `Hello`.
- Identity key is no longer regenerated on a transient KeyStore error.

### Known limitations
- Read state and deletions of messages are not synced back to the phone
  (non-default SMS app, ADR-0011). RCS is not supported.
- Wayland: desktop to phone clipboard only while the Tether window has focus.
- Untested on device: MMS send on a carrier, GNOME Wayland session.

## [0.1.0] - 2026-11-08

Milestone 1: pairing (SAS and QR), notification mirroring with actions,
replies and dismiss sync, battery status, `.deb` packaging.

[0.3.0]: https://github.com/Manas-salian/tether/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Manas-salian/tether/compare/v0.1.0-m1...v0.2.0
[0.1.0]: https://github.com/Manas-salian/tether/releases/tag/v0.1.0-m1
