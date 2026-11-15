# Tether — session handoff

## Update 2026-11-15: 0.3.0 released (Milestone 3 closed)

Calls, call log, Bluetooth hands-free audio on the PC with echo cancellation
and audio switching are in `v0.3.0`. What was learned getting call audio to
work, the diagnosis recipe and the open items (first of all: occasional
static-like noises during PC calls) are in
`docs/notes/2026-11-15-call-audio-spike.md`; decisions in ADR-0015 and its
amendment. The phone needs one more one-time grant for audio switching:
`adb shell appops set org.tether.android MANAGE_ONGOING_CALLS allow`.

Release note: the draft release's `SHA256SUMS` comes from the Android job and
lists only the APK. Before publishing, download the assets, run
`sha256sum tether-android-<x>.apk tether_<x>-1_amd64.deb > SHA256SUMS`, and
`gh release upload v<x> SHA256SUMS --clobber` (done by hand for 0.3.0).

Field findings from M3 (do not regress):

10. With a phone as audio gateway PipeWire creates the HFP nodes as streams
    (`Stream/Output/Audio`, `Stream/Input/Audio`) and only while the phone
    holds SCO open; WirePlumber links them. The PC can close SCO (card
    profile off) but not open it.
11. Telecom binds our `InCallService` only with the app-op
    `MANAGE_ONGOING_CALLS`; `telecom add-or-remove-call-companion-app` has no
    effect on One UI 8.5.
12. Echo cancellation must run in monitor mode (caller's voice stays on the
    real sink); routing both directions through virtual devices caused
    drop-outs.

Next: Milestone 4 (enhanced adb tier) per `docs/roadmap.md`; its auto-grants
step should include `MANAGE_ONGOING_CALLS`.

---

## Update 2026-11-11: 0.2.0 released (Milestone 2 closed)

`v0.2.0` is tagged and published on GitHub with the CI-built `.deb`, a signed
APK and `SHA256SUMS`. The installed `.deb` on this machine and the debug APK on
the A55 run the M2 code; the phone has the M2 runtime permissions plus the adb
grants (`READ_LOGS`, `SYSTEM_ALERT_WINDOW`, `MANAGE_EXTERNAL_STORAGE`). What is
verified and what carries over is in `docs/roadmap.md` "Milestone 2 status".

Release process (now automated): bump `desktop/Cargo.toml` and
`android/app/build.gradle.kts` (versionCode + versionName), update
`CHANGELOG.md`, push to `main` and wait for green CI, then push an annotated
`v*` tag. CI builds the `.deb` and a signed APK into a draft release (signing
secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`,
`ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` are set); write notes and publish
with `gh release edit v<x> --draft=false --latest`. The release keystore is at
`~/.config/tether-signing/` (symlinked as `android/keystore.properties`,
gitignored); back it up. CI uses the latest stable Rust, which may be newer than
the local toolchain: run `cargo +<ci version> clippy --workspace --all-targets
-- -D warnings` before tagging.

Field findings from M2 (do not regress):

7. SMS/MMS change notifications go to `content://sms` and `content://mms`, not
   to descendants of `content://mms-sms/`; observe all three.
8. One UI logs `Denying clipboard access to <pkg>,` (AOSP: `Denied …`); the
   background clipboard watcher matches `clipboard access to <pkg>`.
9. Photo deletes with all-files access may still be refused by the provider on
   some builds; fall back to deleting the file and rescanning.

Next: Milestone 3 (calls) per `docs/roadmap.md`, plus the carried-over M2
verification rows.

---

# Previous handoff (2026-11-08, end of Milestone 1 bring-up)

Read this first in a new session, then `docs/roadmap.md` (canonical plan, all
milestones), `docs/adr/` (decisions), `docs/protocol.md`, `docs/dbus-api.md`,
`docs/feature-parity.md`.

## Where things stand

Milestone 1 (pairing + notifications + battery) is **built, packaged and working end to
end** on the author's hardware, with a cluster of pairing/unpairing UX bugs left open
(see "Known bugs"). The user decided to move on to Milestone 2 and fix those alongside.

| Component | State | Entry points |
|---|---|---|
| `tether-core` (Rust) | identity, TLS 1.3 TOFU/pinning, framing, SAS/QR pairing, Avahi + UDP beacon discovery, sessions, stale-trust handling, blob cache; 14 unit + 5 integration tests | `desktop/crates/tether-core/src/{core/,session.rs,pairing.rs,discovery/}` |
| `tetherd` (Rust) | D-Bus `org.tether.Daemon` per `docs/dbus-api.md`, freedesktop notification mirror, low-battery alert, config in `~/.config/tether/config.toml` | `desktop/crates/tetherd/src/{dbus/,notify.rs}` |
| `tether-cli` (Rust) | `devices`, `watch`, `pair`, `confirm`, `reject`, `unpair`, `connect`, `qr`, `add`, `notifications`, `notify-act`, `dismiss`, `self` | `desktop/crates/tether-cli/src/main.rs` |
| `tether` (GTK4/libadwaita) | sidebar + device page, pairing card/dialog, QR dialog, preferences, per-app toggles, tray (ksni), `--mock`, `--background` | `desktop/crates/tether-gtk/src/` |
| Android app | Kotlin/Compose, minSdk 34; AndroidKeyStore identity, mutual TLS, NSD + beacon discovery, FGS `connectedDevice`, NotificationListenerService bridge with actions/replies/dismiss, onboarding | `android/app/src/main/java/org/tether/android/` |
| Packaging | `.deb` via `cargo deb -p tetherd` (one package `tether`), systemd user unit, D-Bus activation, ufw profile | `desktop/packaging/`, `desktop/crates/tetherd/Cargo.toml` |
| Docs/CI | ADRs 0001–0011 (+0005 amendment), parity matrix, onboarding guide, GitHub workflows | `docs/`, `.github/workflows/` |

Installed on this machine: `/usr/bin/{tetherd,tether,tether-cli}` from
`desktop/target/debian/tether_0.1.0-1_amd64.deb` (built 2026-11-08 12:08, includes all
fixes below). `tetherd.service` is enabled as a user unit. Identity/trust live in
`~/.local/share/tether/`, icon cache in `~/.cache/tether/blobs/`.

Test phone: Samsung Galaxy A55 (SM-A556E), Android 16 / One UI 8.5, device id
`7ffe27ee…`, Wi-Fi `192.168.0.164`. Desktop id `e9719678…`, `192.168.0.192`.
Latest debug APK (`android/app/build/outputs/apk/debug/app-debug.apk`) is installed and
paired.

## Field findings baked into the code (do not regress)

1. **AndroidKeyStore TLS keys need `DIGEST_NONE`** — Conscrypt signs the TLS 1.3
   CertificateVerify as a pre-hashed NONEwithECDSA operation. `Identity.kt` regenerates
   legacy keys. Symptom otherwise: `KeyStoreException: Incompatible digest`, desktop sees
   the connection drop mid-handshake.
2. **Phone TLS listener must run whenever the app is visible** (`TetherApp` starts the
   service on foreground), or a desktop cannot dial it before anything is trusted.
3. **`REQUEST_COMPANION_SELF_MANAGED` is `signature|privileged` on this build** →
   self-managed CDM association is impossible for sideloaded apps; onboarding skips the
   step. ADR 0005 amendment has the plan (Bluetooth-filter association in M3, OTP
   visibility via adb appops in M4).
4. **Stale trust** (`docs/protocol.md` "Stale trust"): restricted frames on an unpaired
   session are ignored and answered with one `Unpair`; `Unpair` is allowed on unpaired
   sessions; pending `Unpair` notices are delivered on next contact; the phone applies
   real backoff when a session dies right after `Hello`. Without this, a one-sided
   unpair produced a 1 s reconnect loop and UI flicker.
5. **GTK pages re-bind when the daemon restarts** (`window.rs::page_for`), otherwise the
   page shows stale state (no SAS, no Disconnect/Unpair) while the sidebar is current.
6. QR URI carries only real LAN addresses (docker/veth bridges excluded) with compact
   percent-encoding.

## Known bugs / open UX issues (pair, unpair, disconnect)

The user reports "quite a few bugs" in the pair/unpair/disconnect area after the fixes
above; the last `.deb` (12:08) and APK were installed but **not re-tested by the user**.
Treat all of the following as open until a systematic test pass is done:

- **Desktop "Disconnect" is undone within seconds**: the phone's reconnect loop redials
  immediately. There is no "stay disconnected" signal in the protocol. Options: send a
  `PairReject`/new `Hold{seconds}` frame, or replace Disconnect with "Pause sync" that
  keeps the session but mutes features. Decide, ADR it, implement on both sides.
- **Unpair from the phone while connected**: desktop should drop to "Available to pair"
  without flicker; a one-off redial-as-paired race was fixed on the phone
  (`TetherEngine.unpair` now removes trust first) — unverified on device.
- **Unpair from the desktop while the phone is offline → phone comes back**: pending
  `Unpair` delivery implemented, unverified on device.
- **Re-pair right after unpair**: verify the SAS shows on both sides and that the
  desktop page shows Disconnect/Unpair afterwards (page re-bind fix, unverified by user).
- `tether-cli confirm` prompts interactively and defaults to **reject** without a TTY;
  add `--yes` and make the prompt default explicit.
- Old device records for a regenerated phone identity linger up to 5 minutes
  ("forget idle unpaired devices"); cosmetic.
- Desktop notification for an incoming pair request: none yet (only the GTK dialog).

Suggested approach for the new session: write the pair/unpair/disconnect state matrix
(initiator × connected/offline × paired/unpaired) as integration tests in
`tether-core/tests/`, drive the phone with `adb` where possible, and fix against the
matrix rather than ad hoc.

## Pending verification (never run)

- GNOME Wayland session: notifications, tray (needs AppIndicator extension), app render.
- Phone reboot → `BootReceiver` starts the service → reconnects without opening the app.
- QR scan pairing path end to end (SAS path is what has been exercised).
- Low-battery desktop alert (needs a real discharge below 15 %).
- `.deb` upgrade path over an existing install (done twice manually with `dpkg -i`, fine).
- Second desktop / second phone (multi-device).

## Dev loop that works

```sh
# Desktop
cd desktop
cargo build --workspace                       # debug binaries in target/
cargo test --workspace --features tether-gtk/mock
cargo clippy --workspace --all-targets -- -D warnings && cargo fmt --all --check
systemctl --user stop tetherd                 # when running a debug daemon instead
RUST_LOG=info ./target/debug/tetherd          # kill with: pkill -x tetherd   (never pkill -f: it matches your own shell)
./target/debug/tether-cli devices | watch | qr | notifications <id-prefix>
busctl --user call org.tether.Daemon /org/tether/Devices/<id> org.tether.Device1 RequestPair|ConfirmPair|Unpair
RUST_LOG=tether=debug ./target/debug/tether   # GTK app; --mock for the fake backend
cargo build --release --workspace && cargo deb -p tetherd --no-build   # .deb in target/debian/
sudo dpkg -i target/debian/tether_0.1.0-1_amd64.deb && systemctl --user restart tetherd

# Android (SDK at ~/Android/Sdk, Gradle 8.11.1 wrapper already seeded)
cd android
./gradlew :app:assembleDebug :app:testDebugUnitTest
adb install -r app/build/outputs/apk/debug/app-debug.apk       # keeps pairing
adb logcat -v time | grep -E "Tether\."                        # tags: Tether.Engine/Session/Pairing/Nsd/Beacon/NotifBridge/Service/Identity/Cdm
adb shell cmd notification post -S bigtext -t "Title" tag "text"   # synthetic notification
adb shell dumpsys deviceidle force-idle / unforce               # Doze test
```

Gotchas: in Claude Code background shells `cd` is unreliable — pass
`--manifest-path /home/manas/Desktop/linux-phonelink/desktop/Cargo.toml`. The GTK stream
used `CARGO_TARGET_DIR=desktop/target-gtk`; the default `desktop/target` is fine now.
Screenshots of the GTK window: `DISPLAY=:1`, find the window via `xprop WM_CLASS`
containing `tether`, then `import -window <id> out.png`.

## Next: Milestone 2

`docs/roadmap.md` → "Milestone 2 — Messages & everyday sync" lists the protocol
additions (messages/contacts/media/files/photos/misc protos), Android work (permissions,
`SmsRepository`, MMS via Klinker or own PDU, contacts vCards, `MediaSessionManager`, DND,
ring, connectivity, clipboard tile, share-sheet target, MediaStore thumbnails) and desktop
work (SQLite cache, Messages view, MPRIS player, Photos grid with drag-out, file
send/receive, clipboard). Start by adding the new `.proto` files under `proto/tether/v1/`
and extending `Envelope`; both codegens pick them up automatically (prost via protox,
Wire via `sourcePath`). Keep the capability list in `Hello` in sync on both sides
(`tether-core/src/lib.rs::CAPABILITIES`, `android/.../transport/Protocol.kt`).

Parallelisation that worked in this session: one agent per stream (Rust core/daemon,
Android, GTK, docs/packaging) after the protocol contract is written; integrate on the
real device at the end.
