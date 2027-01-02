# Tether — session handoff (2026-11-16, M4.3 addendum 2026-11-28)

> **2026-11-28:** M4.3 (phone as webcam) is built on branch `m4.3-webcam`,
> status and open checks are in
> `docs/roadmap.md` "Milestone 4 phasing and status", design in ADR-0019.
> The A55 now runs Android 17 (sdk 37). Device tests of the camera count
> frames and statistics only; never save or view camera frames.
> Checked by the user: webcam in a call app, over USB and over Wireless
> debugging. Open: the polkit set-up from the installed package, `persist`,
> locked phone, camera privacy switch. Released as 0.5.0 on 2026-12-05,
> together with the rename to Tetheron and the tarball with an install
> script for Fedora and Arch (untested there).

> **2026-12-15:** Milestone 4.4 is released as 0.6.0 (pull request 22):
> code pairing with commit and reveal and limits for unpaired peers
> (ADR-0020), notifications by app, photo download in bulk, dual SIM,
> "Send to" in the file manager, AppImage, `cargo audit` / `cargo deny`,
> translation groundwork (ADR-0021). The maintainer's desktop now runs the
> AppImage from `~/Applications`; the `.deb` is removed and the old data is
> in `~/tetheron-backup-2026-12-15/`. Open: Dependabot pull requests,
> Wireless debugging has to be paired again (new adb key), phone to desktop
> clipboard failed once without a found cause, the unverified items in the
> changelog notes of 0.6.0, then Milestone 5.

> **2026-12-27:** Builds for 64-bit ARM (issue 40) are merged (pull request
> 45): the Desktop workflow's `check` and `package`
> jobs run on `ubuntu-24.04` and on `ubuntu-24.04-arm`, and a tag also
> publishes the `arm64` Debian package and the `aarch64` tarball and
> AppImage (ADR-0008, amendment of 2026-12-27). A user has run them on an
> ARM computer since (note of 2026-12-31). The user guide says "the release after 0.6.0" where the
> version belongs; write the number in when it is decided. Pull request 44
> (shell completions, issue 10, from a contributor) was merged on
> 2026-12-28 after its bash script was repaired (clap-rs/clap#6421);
> issue 10 stays open for installing the scripts with the packages.
> `cargo audit` and `cargo deny` failed on every branch from 2026-12-26
> with RUSTSEC-2026-0724 (zbus before 5.19.1 can be cut off from the bus
> by one message) and a yanked `field-offset`; the lock file now has zbus
> 5.19.1 and `field-offset` 0.3.8. The move to zbus 6 is still open: it
> puts `#[zbus::proxy]` behind a feature named `proxy` and deprecates
> `zbus::zvariant::OwnedObjectPath` (Dependabot's pull request 28 fails the
> job `fmt, clippy, test` on that). The Android workflow failed once on
> `main` on 2026-12-15 (after pull request 31, Gradle wrapper 9.9.4); the
> same commit passed when the job was run again on 2026-12-28, and the
> first log was gone by then. Private vulnerability reporting, which
> `SECURITY.md` points to, was switched off for the repository until
> 2026-12-28; a report came by email on 2026-12-16 instead, about the
> phone confirming a pairing on `qr_accepted` without a QR proof in 0.5.0,
> which 0.6.0 had already fixed. Pull requests 44 and 45 are merged.
> Russian is the first language offered besides English (pull request 46
> from a contributor, complete for both apps): `ru` is in
> `locales_config.xml`, in `desktop/po/LINGUAS` and in the package's file
> list. It stays offered only while it is complete, so English text that
> changes needs the translator again (he is `kusaida` on GitHub).
> **2026-12-31:** A user tested the ARM tarball and AppImage on an Apple
> M1 Pro with a Motorola phone (issue 40; table in
> `docs/reference/supported-platforms.md`, "Tested by users"); the enhanced
> tier and call audio are still untested on ARM. Simplified Chinese is
> offered in the Android app (pull request 56, `zh-CN` in
> `locales_config.xml`); the same contributor, `dongfang20101113`, has
> issue 55 for the desktop catalogue and was sent five wording questions in
> pull request 56. The reporter of the `qr_accepted` flaw confirmed that
> 0.6.0 closes it and is named in the changelog and the 0.6.0 release
> notes. Open Dependabot pull requests: 49 to 54 (54 is zbus 6.9.0 and
> needs code changes) and the Android ones 30, 32, 33, 43, which fail.
> **2026-12-31:** The desktop is on zbus 6 (pull request 58, with sha2
> 0.11, hmac 0.13, prost 0.14 and protox 0.10). What changed in the code:
> proxies no longer take `gen_blocking`, builder setters return the builder
> and only `build()` can fail, queue sizes are `NonZeroUsize`,
> `zbus::zvariant::Value` is `zbus::Variant`. `ksni` (tray) still depends
> on zbus 5, so both are linked. Checked: the workspace's tests, and the
> daemon with `tether-cli` on a private session bus in an Ubuntu 24.04
> container (methods, properties, errors, signals). Not checked: the GTK
> app on a real desktop, and anything with a phone. That container image
> (`tetheron-build:local`, the packages of the Desktop workflow) is how the
> GTK crates are built on the development machine, which has no GTK `-dev`
> packages.
> **2026-12-31:** The Android build moved in one step, because the four
> Dependabot pull requests (30, 32, 33, 43) each fail alone: Kotlin 2.5
> needs Wire 7, Wire 7 needs the Android Gradle Plugin 9, and the new
> Compose and Navigation need `compileSdk` 37.2. The plugin
> `org.jetbrains.kotlin.android` is gone (Kotlin support is built into the
> Android Gradle Plugin 9). `targetSdk` stays 35. Checked: 215 unit tests,
> the debug build, and the minified release build, whose manifest has the
> same 38 permissions and whose `org.tether.shell` and `org.tether.proto.v1`
> classes are the ones in the 0.6.0 APK. Not checked: the app on a phone.
> Kotlin 2.5 warns about about 100 unused `runCatching` results; they are
> not errors and were left. On the development machine the Gradle wrapper
> cannot download its distribution (timeout of 10 s); the Gradle 9.9.4
> under `~/.gradle/wrapper/dists` was run directly.
> **2027-01-02:** Do Not Disturb sync (issue 20, ADR-0022) is on branch
> `feat/dnd-sync`: the daemon copies a change between the desktop's own
> switch and the phone, setting `DndSync`, off by default, no protocol
> change. Checked on Cinnamon (X11) with a debug daemon and the fake phone
> (its new hooks `dnd-on` and `dnd-off`), both directions. Not checked:
> GNOME, Plasma, Xfce, a real phone, the Preferences row in the running
> app. The four new strings were translated into Russian and Simplified
> Chinese by the maintainer's side and wait for the translators' look.
> Issue 73 (U+0000 in a string from the phone makes the bus drop the
> daemon) is confirmed and the reporter was asked whether he wants to fix
> it; every phone string that goes onto D-Bus is exposed, not only SMS.
> **2027-01-02:** The update check (ADR-0023, `docs/roadmap.md` "Updates")
> is decided through phase 3 and phase 1 is on branch `feat/update-check`,
> which is stacked on `feat/dnd-sync`: on by default with a switch, the
> daemon and the Android app each ask GitHub's `releases/latest` once a day,
> notice only. Checked: the daemon against GitHub. Not checked: the desktop
> app's banner and the whole Android side on a phone. The new strings of
> both apps were translated into Russian and Simplified Chinese on the
> maintainer's side and wait for the translators. Next: phase 2 (CI signs
> `SHA256SUMS`, public key in the daemon), then phase 3 (AppImage
> self-update, Android in-app install).

Read this first in a new session, then `docs/roadmap.md` (plan and status of
every milestone), `docs/adr/` (decisions), `docs/reference/protocol.md`,
`docs/reference/dbus-api.md`, `docs/reference/feature-parity.md` and the notes under
`docs/notes/`.

## Where things stand

| Release | Date | Content |
|---|---|---|
| 0.1.0 | 2026-11-08 | M1: pairing, notifications, battery |
| 0.2.0 | 2026-11-11 | M2: messages, contacts, media, photos, files, clipboard |
| 0.3.0 | 2026-11-15 | M3: calls, call log, Bluetooth call audio on the PC |
| 0.4.0 | 2026-11-16 | M4.1 + M4.2: enhanced tier (adb), phone screen, app windows, phone audio |
| 0.4.1 | 2026-11-16 | New app logo on desktop and Android |
| 0.5.0 | 2026-12-05 | M4.3: phone as webcam; renamed to Tetheron; tarball with install script |
| 0.6.0 | 2026-12-15 | M4.4: pairing commit and reveal, limits before pairing, notifications by app, photo download, dual SIM, file manager entry, AppImage, translation groundwork |

Next: the open checks of M4.2 and M4.3 (below and in the note above), the
issues on GitHub, then M5.

Machine and phone: Linux Mint 22.2, Cinnamon/X11, NVIDIA GPU (no VA-API
decoder), PipeWire 1.0.5, adb 35.0.0. Galaxy A55 (SM-A556E), Android 16 /
One UI 8.5. It is the maintainer's daily phone.

## What the last session did (2026-11-15 to 16)

1. **Call audio (M3) made to work and released as 0.3.0.** Three root
   causes: the daemon looked for the wrong PipeWire node classes; Android 16
   binds our in-call service only with the app-op `MANAGE_ONGOING_CALLS`;
   calls on laptop speakers need echo cancellation (WebRTC canceller in
   monitor mode). Full account: `docs/notes/2026-11-15-call-audio-spike.md`.
2. **Milestone 4 research and contract.** Two research reports
   (`docs/notes/m4-research-shell-helper.md`, `m4-research-desktop.md`),
   ADR-0016 (adb integration), ADR-0017 (shell helper), ADR-0018 (media
   pipeline), `proto/tether/v1/shell.proto` and `enhance.proto`.
3. **M4.1 built and verified with the user:** adb set-up over USB and
   Wireless debugging (QR pairing), device linking, shell helper with probed
   abilities, grants, clipboard through the helper, whole-screen mirroring
   with input and screen off, set-up wizard, mirror window.
4. **M4.2 built, partly verified:** app list, app windows on virtual
   displays, pin to desktop, phone audio on the PC. What is and is not
   verified: `docs/notes/2026-11-15-m4-session-notes.md`.
5. **Released 0.4.0** with M4.2 marked as not fully verified.

The session notes also record **privacy incidents** during automated device
tests and the rules that follow from them. Read them before running any
test against the phone.

## Open items, in order

1. Verify on the A55 (never done): Apps tab, pin to desktop, phone audio
   through the daemon (latency, crackle), a call during phone audio, an app
   already open on the phone's own screen.
2. Call audio: occasional static-like noises on PC calls (M3 known issue).
3. Enhanced tier unknowns: re-arm of Wireless debugging after a phone
   reboot, Samsung Auto Blocker, measured mirror latency, physical rotation,
   Wayland, VA-API decoders.
4. Contract gaps: no "keep the app on the phone when the window closes"
   option; `Mirrors[].display_id` is always 0; no clipboard "read now"
   message; no diagnostics field in `ShellHello`.
5. Older unverified rows: `docs/roadmap.md` status sections of M1 to M3
   (GNOME Wayland session, MMS send on a carrier, K4/K5/B5 in
   `docs/contributing/checklists/milestone-3.md`).

## Field findings (do not regress)

M1 and M2:

1. AndroidKeyStore TLS keys need `DIGEST_NONE` (Conscrypt signs TLS 1.3
   CertificateVerify pre-hashed).
2. The phone's TLS listener must run whenever the app is visible.
3. `REQUEST_COMPANION_SELF_MANAGED` is `signature|privileged` on One UI
   8.5: no self-managed CDM association for sideloaded apps.
4. Stale trust: restricted frames on an unpaired session are answered with
   one `Unpair`; real backoff when a session dies right after `Hello`.
5. GTK pages re-bind when the daemon restarts.
6. The QR URI carries only real LAN addresses.
7. SMS/MMS change notifications go to `content://sms` and `content://mms`,
   not only `content://mms-sms/`.
8. One UI logs `Denying clipboard access to <pkg>,`; match
   `clipboard access to <pkg>`.
9. Photo deletes may be refused by the provider; fall back to deleting the
   file and rescanning.

M3 (calls):

10. With a phone as audio gateway PipeWire creates the HFP nodes as streams
    (`Stream/Output/Audio`, `Stream/Input/Audio`), only while the phone
    holds SCO open; WirePlumber links them. The PC can close SCO (card
    profile off) but not open it.
11. Telecom binds our `InCallService` only with the app-op
    `MANAGE_ONGOING_CALLS`; `telecom add-or-remove-call-companion-app` has
    no effect on One UI 8.5.
12. Echo cancellation must run in monitor mode; routing both call
    directions through virtual devices caused drop-outs.

M4 (enhanced tier):

13. Wireless debugging keeps its mDNS instance name and changes its port on
    every toggle; a browse does not report that. Resolve the instance again
    before every `adb connect`.
14. One UI switches `adb_wifi_enabled` straight back off when the current
    Wi-Fi network was not allowed for Wireless debugging by the user. Try
    the automatic re-arm once per session, never in a loop.
15. `adb pair` and `adb connect` exit with 0 on failure; parse the output.
16. adb's own mDNS is unusable in distro builds; use Avahi.
17. `uiautomator dump --display-id` ignores the display on One UI 8.5 and
    dumps the main screen. Do not use it in tests.
18. The helper's token goes over stdin, never argv.
19. All ten helper abilities work on Android 16 / One UI 8.5 without a
    fallback; typing into virtual displays was reliable (scrcpy issue 6909
    did not reproduce).
20. The first GStreamer pipeline start with `nvh264dec` takes 2 to 9 s
    under load; later starts are fast.

## Dev loop

```sh
# Desktop (needs libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev)
cd desktop
cargo build --workspace
cargo test --workspace --features tether-gtk/mock
cargo clippy --workspace --all-targets --features tether-gtk/mock -- -D warnings
cargo fmt --all --check
cargo +1.99.1 clippy --workspace --all-targets -- -D warnings   # CI's toolchain
po/update-pot.sh          # after changing any text the user sees; commit po/tether.pot (ADR-0021)

# Run a debug stack in place of the installed one
systemctl --user stop tetherd; pkill -x tether
RUST_LOG=info,tetherd=debug ./target/debug/tetherd &     # never pkill -f
./target/debug/tether &                                   # --mock for the fake backend
./target/debug/tether-cli devices | enhance <id> status | apps <id> | mirror <id>
# back to the installed build
pkill -x tether; pkill -x tetherd; systemctl --user start tetherd

# .deb
cargo build --release --workspace && po/compile.sh && cargo deb -p tetherd --no-build
sudo apt install ./target/debian/tether_<x>-1_amd64.deb && systemctl --user restart tetherd

# Android (SDK at ~/Android/Sdk)
cd android
./gradlew :app:assembleDebug :app:testDebugUnitTest :app:assembleRelease
adb install -r app/build/outputs/apk/debug/app-debug.apk      # keeps pairing
adb logcat -v time | grep -E "Tether\."
python3 tools/helper_test.py --help    # drives the shell helper without the daemon
```

One-time adb grants on a phone (the enhanced set-up wizard applies them
too): `READ_LOGS`, `SYSTEM_ALERT_WINDOW`, `MANAGE_EXTERNAL_STORAGE`,
`MANAGE_ONGOING_CALLS`, `WRITE_SECURE_SETTINGS`; see `README.md`.

Subagents: give each one stack (`android/`, daemon crates, `tether-gtk`),
write the contract (proto, `docs/reference/protocol.md`, `docs/reference/dbus-api.md`, ADR)
first, and resume a stopped agent with a message rather than starting a new
one. Tell them not to run `cargo fmt --all` over each other's crates and
not to leave separate target directories behind.

## Release process

1. Bump `desktop/Cargo.toml` and `android/app/build.gradle.kts`
   (versionCode and versionName); update `CHANGELOG.md`.
2. Clippy with the CI toolchain, tests, push to `main`, wait for green CI.
3. Push an annotated `v*` tag. CI builds the `.deb`, the tarball, the
   AppImage with its `.zsync` file and a signed APK into a draft release
   (signing secrets are set in the repository).
4. CI also writes `SHA256SUMS` over all five files (workflow "Release
   checksums", after each of the two build workflows). Wait for its last
   run, then check: `gh release download v<x>` into an empty directory and
   `sha256sum -c SHA256SUMS` must print `OK` five times.
5. `gh release edit v<x> --title … --notes-file … --draft=false --latest`.

The release keystore is at `~/.config/tether-signing/` (symlinked as
`android/keystore.properties`, gitignored); back it up. Signer SHA-256
`dd87db65274499ba7aab364bce0bf70662dca61de6e2119ba4f97b56288c57cf`.
