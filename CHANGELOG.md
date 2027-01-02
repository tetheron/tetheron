# Changelog

All notable changes to Tetheron (called Tether until December 2026) are
documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/) (pre-1.0: a minor bump marks a
major feature release and may change the wire protocol additively).

## [Unreleased]

### Added
- **Update check.** Once a day the daemon and the Android app each ask
  GitHub whether a newer release of Tetheron exists. The desktop app shows a
  banner, the phone a row in Settings, and each side one notification for a
  version; `tether-cli update` looks at once. Nothing is downloaded or
  installed. The request carries the Tetheron version and nothing about you
  or your devices. On by default; switch it off in Preferences, in the
  phone's Settings, or with `tether-cli config update-check false`. This is
  the first and only request Tetheron makes to the internet
  (`docs/how-to/check-for-updates.md`, ADR-0023).
- **Do Not Disturb sync** between the desktop and the phone: switch it on or
  off on one, and the other follows. Off by default; turn it on in
  Preferences (**Sync do not disturb**) or with
  `tether-cli config dnd-sync true`. It uses the desktop's own switch on
  GNOME, Cinnamon, KDE Plasma and Xfce, and needs no new version of the
  Android app. Checked on Cinnamon with a simulated phone; not yet on the
  other desktops or with a real phone. Requested by giaaaacomo (#20,
  ADR-0022).
- An optional nautilus-python extension puts each paired phone directly in
  the right-click menu of GNOME Files 43 and newer (#41). Underscores in
  phone names are shown literally.
- **Simplified Chinese** for the Android app, desktop app and daemon
  notifications. The phone offers it under Settings, Apps, Tetheron, Language.
  The desktop follows the session language. Translated by dongfang20101113
  (#55, #56).
- **Builds for 64-bit ARM** (`aarch64`, `arm64`), for example Linux on Apple
  silicon. Each release also carries `tether_<version>-1_arm64.deb`,
  `tether-<version>-linux-aarch64.tar.gz` and
  `Tetheron-<version>-aarch64.AppImage` with its `.zsync` file. They are
  built, unit-tested and packaged on an ARM machine in CI, with the same
  steps as the x86-64 files. Requested and tested by jitunayak on an Apple
  M1 Pro with 16 KiB pages (Aurora Fedora Remix, GNOME on Wayland) and a
  Motorola phone: the tarball, the AppImage, pairing and the features that
  need no adb. The enhanced tier was reported working there too and still
  needs testing part by part; call audio was not tried (#40, ADR-0008,
  amendment of 2026-12-27).
- **Russian**, the first translation: the Android app, the desktop app and
  the daemon's notifications. The phone offers it under Settings, Apps,
  Tetheron, Language; the desktop follows the session's language.
  Translated by kusaida (#46).
- `tether-cli completions <bash|zsh|fish>` prints a tab completion script for
  the shell. Contributed by ysfce (#44).
- The tarball installer suggests a `zypper` command on openSUSE. The app
  and daemon name the Tumbleweed packages for missing GStreamer plug-ins
  and the virtual camera (#9).

### Security
- zbus 5.19.1. With earlier versions one D-Bus message with a header field
  that zbus does not know, sent by another program of the same user, could
  stop the daemon and the app from reading the bus (RUSTSEC-2026-0724).

### Changed
- The desktop app now says **Tetheron** in menus, preferences and messages.
  The phone also uses **Tetheron** when it has no name to announce on the
  local network. Commands, paths and the virtual camera name are unchanged
  (#4).
- Android build: Android Gradle Plugin 9.5, Kotlin 2.5, Wire 7.2, Compose
  2026.12 and the other libraries' current versions. The app is compiled
  against Android 17 (API 37.2); it still targets Android 15 and runs on
  Android 14 and newer, and asks for the same permissions.
- The tarball's `install.sh` refuses a tarball that was built for another
  processor and names the one to download. Before, its check passed and it
  installed programs that could not start.
- Desktop dependencies: zbus 6 (D-Bus), sha2 0.11 and hmac 0.13, prost 0.14
  and protox 0.10. Nothing changes on the bus or on the wire. The tray icon
  still brings zbus 5 with it.

### Fixed
- `tether-cli photos` and `save-photos` reject unknown media kinds. A typo
  in `--kind` could select the whole gallery. `save-photos --since` also
  rejects dates such as 31 April that used to roll into the next month.
- In Messages, email addresses with the same digits no longer count as the
  same recipient. Those digits no longer suggest unrelated phone numbers
  (#61).

## [0.6.0] - 2026-12-15

Hardening and tester feedback (Milestone 4.4).

Protocol v1, additive (`PairRequest.commitment`, `PairReveal`, capability
`pair.commit`). Pairing with the six-digit code needs this version on both
devices; QR pairing works with older versions; existing pairings carry over.

### Security
- **Pairing with the six-digit code could be defeated by someone in the
  middle of the first connection.** Both nonces crossed the network in the
  clear, so an attacker could search for a nonce that made both screens show
  the same digits. The device that starts pairing now commits to its nonce
  and reveals it only after it has the other one (ADR-0020). QR pairing was
  not affected. Reported by an early tester.
- The phone confirmed a pairing by itself when the desktop answered
  `qr_accepted`, even when the phone had sent no QR proof. It now does so
  only for a pairing it started from a QR code. Found and reported
  independently by Andy Hawkins, with a patch for 0.5.0.
- Devices that are not paired get limits: connections per address, frames of
  at most 64 KiB, one pairing prompt at a time, five pairing requests per
  minute, and a wait of 30 seconds to 10 minutes after a rejected request.
- A frame's memory is set aside as its bytes arrive, not from the length it
  announces.
- A session the device dialled is closed when another, untrusted device
  answers. Records of devices seen on the network are capped at 64 and their
  names cleaned.
- A pairing stored by one side only is found and removed at the next
  connection.
- Fixed a crash in debug builds on a peer's `seq` of 2^64-1, and removed
  slicing of ids and hashes that could panic on malformed local files. The
  daemon no longer builds with `unwrap` or `expect` outside tests.
- The Bluetooth pairing code is no longer written to the log.
- Text from the phone is escaped in desktop notifications.
- Dependencies updated for RUSTSEC-2026-0649, -0650, -0659 (`serde_json`)
  and -0592 (`url`).

### Changed
- Pairing screens offer the QR code first and the six-digit code as the
  alternative. A failed pairing says why and what to do.
- Desktop notifications name the app: "App · Title". Several notifications
  of one app are shown as one, unless **Group pop-ups by app** is switched
  off. The list in the app is grouped by app with **Dismiss All** (#19).
- Notifications that were already shown do not pop up again after a
  reconnect.
- A call to a SIM the phone no longer has fails with `unknown_sim`; it used
  to go out on the default SIM.

### Added
- **Send to** *phone* **using Tetheron** in the file manager's right-click
  menu (Nemo, Dolphin, and under **Scripts** in GNOME Files), one entry for
  each paired phone. A desktop notification says when the files arrived or
  why they were not sent. Switch it off with **Send to phone from the file
  manager** in Preferences or `tether-cli config file-manager-entries
  false`. `tether-cli send-file --notify`, `FileManagerEntries` and
  `SendFilesWithNotification` on D-Bus.
- Photos: select with Ctrl and Shift click or by dragging a frame, then
  **Download** or **Download to…**, with progress, Cancel and a summary.
  Files are never overwritten (`name (2).jpg`). `tether-cli save-photos`.
- Dual SIM: **Call with** in the dialler remembers the SIM per phone and
  proposes the SIM last used for a number. When the phone asks every time,
  the desktop asks. A reply to a message uses the SIM of the conversation.
- The Android app's text is in string resources and can be translated
  (#13); see "Translate Tetheron" in the contributor guide.
- The desktop app and the daemon can be translated. Their text goes through
  gettext (text domain `tether`); translators work on a `.po` file made from
  `desktop/po/tether.pot`. No language is offered yet: a language is
  compiled and installed once its translation is complete and it is listed
  in `desktop/po/LINGUAS`. The `.deb`, the tarball and the AppImage install
  the catalogues under `share/locale`. `tether-cli` stays English. See
  "Translate Tetheron" in the documentation and ADR-0021 (#13).
- The README and the install guide name the AUR package `tetheron-bin`, a
  repackaged tarball maintained outside this project, as the way to install
  on Arch Linux. The tarball and its install script stay as the alternative.

- An AppImage, `Tetheron-<version>-x86_64.AppImage`: the daemon, the app
  and `tether-cli` in one file that runs without `sudo`, with GTK 4 and
  libadwaita inside. It needs glibc 2.39, GLib 2.80 and GStreamer 1.24 or
  newer. At its first start the app sets up the daemon's service, the menu
  entry and `tether-cli` for your user, and it follows the file when you
  move or replace it. `--uninstall` removes the set-up.
  `sudo <AppImage> --install-system` adds the root-owned parts for phone as
  webcam. See "Install the AppImage" in the documentation (#15).
- `SHA256SUMS` on the releases page lists every file of a release: the
  `.deb`, the tarball, the AppImage, its `.zsync` file and the APK. CI
  writes it; before, it listed only the APK until the maintainer replaced
  it by hand (#7).
- Release files carry a build provenance attestation
  (`gh attestation verify <file> --repo tetheron/tetheron`).
- CI: `cargo deny` and `cargo audit` check the desktop dependencies for
  known vulnerabilities, yanked crates, licences and sources on every change
  and every week. `shellcheck` lints the packaging scripts (#5). The
  tarball, its install script and the AppImage are built and tested on
  every change, not only on release day (#6). The desktop entry and the
  AppStream metainfo are validated (#11). Dependabot proposes dependency
  updates weekly.

### Fixed
- **Send files…** stayed disabled after a first pairing until the app was
  started again.
- The empty Files tab was cut off.
- `tether --pairing-qr` opens the window with the **Pair by QR** dialog, in
  the running app when there is one. The launcher action "Show pairing QR"
  runs it (#3).
- Tarball: after `install.sh`, a session bus run by `dbus-broker` (Fedora,
  Arch Linux) answered `The name is not activatable` until the next login, so
  the daemon did not start on demand. The script now tells the bus of the
  user who ran `sudo` to read its service files again, prints the command for
  other users, and prints a note when the bus does not read the prefix's
  `share` directory at all (`XDG_DATA_DIRS`) (#2).
- Phone as webcam: **Always create** (`webcam-setup persist`) no longer
  refuses when another program's file sets options for `v4l2loopback`. It
  leaves that file alone and enables `tether-webcam.service`, which adds the
  Tetheron camera next to the other program's at every boot (#2).
- At daemon start, `adb start-server` and the `adb connect` to a phone found
  over mDNS could each start an adb server. The second one aborted and left a
  core dump in the journal, and screen mirroring and the webcam came back
  only about 20 seconds later. Commands now wait for the one server start
  (#2).

### Notes
- Tested on a Galaxy A55 (Android 17) with Linux Mint 22.2 (Cinnamon, X11):
  pairing by code from each side and by QR code, a rejected request and a
  retry, notification groups, photo download, a call on each SIM, sending
  files, the Nemo entry, the AppImage.
- Not tested: Wayland, other distributions, the entries for Files and
  Dolphin, the AppImage's `--install-system`, QR pairing between 0.5.0 and
  0.6.0 on a phone, Wireless debugging after the AppImage was set up.
- After an update from 0.5.0 a paired phone stays paired. To pair again with
  the six-digit code, update both the phone app and the desktop.
- No translation is included yet; see "Translate Tetheron" in the
  contributor guide.

## [0.5.0] - 2026-12-05

Milestone 4, part 3: phone as webcam. Protocol v1, additive (helper ability
`camera`, camera messages in the shell helper protocol).

### Changed
- **The project is now called Tetheron.** The desktop app's window, launcher
  entry, tray icon and About dialog and the Android app's label say Tetheron.
  Programs (`tether`, `tetherd`, `tether-cli`), package names, D-Bus names,
  the Android application id and paths are unchanged, so installations and
  pairings carry over. The repository moved to
  <https://github.com/tetheron/tetheron>.
- The AppStream description and release list were brought up to date.

### Fixed
- The clipboard text in Preferences on Wayland no longer points to a "Send
  clipboard" button that does not exist.
- The phone's QR scanner names the desktop menu entry as it is: "Show pairing
  QR…".

### Added
- **Install script for Fedora, Arch Linux and other distributions**: releases
  carry `tether-<version>-linux-x86_64.tar.gz` beside the `.deb`. Its
  `install.sh` checks the dependencies, prints the `dnf` or `pacman` command
  for what is missing, installs the programs under `/usr/local` and enables
  the daemon. `sudo /usr/local/bin/tether-uninstall` removes them. Needs
  glibc 2.39, GTK 4.14 and libadwaita 1.5 or newer. Not yet tested on Fedora
  or Arch.
- Hints for a missing package name the package of the distribution in use:
  the install command in the **Virtual camera** dialog (`apt`, `dnf` or
  `pacman`) and the GStreamer packages in the phone screen window's banner
  and in the daemon's messages. Debian, Fedora and Arch families are known;
  elsewhere the hint describes the component.
- **Phone as webcam**: "Use as webcam" on the Overview tab makes the
  phone's camera a virtual camera ("Tether Phone Camera") that call apps and
  browsers list like any webcam. Works over USB and over Wireless debugging.
  Front or back camera, rotation, mirroring, torch and zoom can be changed
  while it runs; the picture is 1280 x 720 at 30 fps by default
  (`webcam_size`, `webcam_fps`). Needs the enhanced tier.
- **Virtual camera set-up**: a dialog that checks for the `v4l2loopback`
  kernel module, shows the install command when it is missing, and creates
  the camera device after one password prompt, optionally at every start.
  Nothing is loaded without asking.
- `tether-cli webcam <id> …` and `tether-cli webcam-setup …`.

### Notes
- Call apps list the camera only while the switch is on, and the phone's
  camera stays on for as long as it is.
- Another app that opens the camera on the phone takes it away from the
  webcam.
- Install `v4l2loopback-dkms` to use the feature (suggested, not pulled in
  by the package). With Secure Boot the module must be signed with an
  enrolled key.
- Not yet tested: the password prompt from the installed service, the
  create-at-every-start files, a locked phone, the phone's camera privacy
  switch, Wayland.

## [0.4.1] - 2026-11-16

### Changed
- **New logo**: the desktop app icon, its symbolic variant and the Android
  launcher icon now show the two-faced bust on an orange background. No
  functional or protocol changes.

## [0.4.0] - 2026-11-16

Milestone 4, parts 1 and 2: the enhanced tier. With a one-time adb set-up the
desktop can show and control the phone's screen, open phone apps in their own
windows and play the phone's audio. Protocol v1, additive (capabilities
`enhance`, `apps`; a separate protocol for the shell helper).

### Added
- **Enhanced set-up**: wizard that pairs with the phone's Wireless debugging
  by scanning a QR code (pairing code and USB as alternatives), links the
  adb device to the paired phone and applies the optional grants. The
  daemon uses a private adb server, finds the phone again when its port
  changes and can switch Wireless debugging back on through the app.
- **Phone screen**: whole-screen mirroring in a window with mouse, keyboard,
  scroll and paste, Back/Home/Recents buttons and "screen off while
  mirroring". Hardware decoding where available.
- **Apps**: launcher grid of the phone's apps; each app opens in its own
  resizable window on a virtual display of the phone; pin apps to the
  desktop menu.
- **Phone audio on the PC**: switch on the device page; paused during calls.
- **Clipboard** from the phone without the log-reading workaround while the
  helper runs.
- **Grants** from the desktop: notification access, battery allowlist,
  runtime permissions, all-files access, sensitive notifications, call
  audio switching, Wireless debugging re-arm.
- `tether-cli enhance`, `mirror`, `apps`, `app`, `phone-audio`.
- ADR-0016 (adb integration), ADR-0017 (shell helper), ADR-0018 (media
  pipeline).

### Changed
- The `.deb` now depends on GStreamer plugins (base, good, gl) and
  recommends `gstreamer1.0-plugins-bad` and `gstreamer1.0-libav`.
- Building needs `libgstreamer1.0-dev` and
  `libgstreamer-plugins-base1.0-dev`.

### Known limitations
- Verified on one phone and one PC (Galaxy A55 on Android 16; NVIDIA, X11).
  Whole-screen mirroring and Wireless debugging set-up were tested by hand.
  **The Apps tab, pinning and phone audio playback were not yet tested by
  hand against a real phone**; their parts passed automated and
  helper-level tests.
- A desktop with adb access has a full shell on the phone. Set this up only
  on a PC you trust.
- Protected (`FLAG_SECURE`) screens show black.
- Closing an app window closes the app on that display; there is no option
  to keep it on the phone.
- Wireless debugging switches off when the phone reboots; Tether can switch
  it back on only on Wi-Fi networks you allowed for it on the phone.
- Untested: Wayland, VA-API decoders, Samsung Auto Blocker, measured
  latency. Phone as webcam is not part of this release.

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

[0.6.0]: https://github.com/tetheron/tetheron/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/tetheron/tetheron/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/tetheron/tetheron/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/tetheron/tetheron/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/tetheron/tetheron/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/tetheron/tetheron/compare/v0.1.0-m1...v0.2.0
[0.1.0]: https://github.com/tetheron/tetheron/releases/tag/v0.1.0-m1
