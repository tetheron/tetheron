# Changelog

All notable changes to Tether are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/) (pre-1.0: a minor bump marks a
major feature release and may change the wire protocol additively).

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

[0.2.0]: https://github.com/Manas-salian/tether/compare/v0.1.0-m1...v0.2.0
[0.1.0]: https://github.com/Manas-salian/tether/releases/tag/v0.1.0-m1
