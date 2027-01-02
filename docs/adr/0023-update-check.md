# ADR-0023: Update check against GitHub releases, installed by format

- Status: accepted
- Date: 2027-01-02
- Deciders: maintainer (check on by default with a switch; plan through phase 3)
- Tags: `linux`, `android`, `daemon`, `packaging`, `privacy`

## Context

Tetheron is installed from GitHub releases only (ADR-0008, amended
2026-12-04: no apt repository, no F-Droid). The Android app is sideloaded,
so nothing tells its user about a new version; the `.deb`, the tarball and
the AppImage have no update channel either. Desktop and phone of different
versions is the usual state after a release.

Three things constrain the design:

- The documentation promises that nothing leaves the local network
  (`SECURITY.md`, the FAQ, the security model). An update check is the first
  request to the internet.
- The desktop is installed in three ways. Two of them (`.deb`, tarball) put
  files under the package manager or under root; only the AppImage is a file
  the user owns.
- `SHA256SUMS` in a release proves integrity, not origin: whoever can change
  a release file can change the checksum file.

## Decision

**The check.** One request, `GET
https://api.github.com/repos/tetheron/tetheron/releases/latest`, which leaves
out drafts and pre-releases. It carries a `User-Agent` of `Tetheron/<version>`
and the stored `ETag` (`If-None-Match`), nothing that identifies the user or
the device. Versions are compared as numbers (`major.minor.patch`), never as
text.

- On by default, with one switch on each side: `update_check` in the
  daemon's configuration (D-Bus `UpdateCheck`, Preferences, `tether-cli
  config update-check`) and **Check for updates** in the Android app's
  settings. Switched off, no request is made.
- The daemon does the desktop's check: it always runs, the app does not, and
  no new process is added. The Android app does its own in its existing
  foreground service, so a phone without a desktop in reach still learns.
- Not at start. The first check comes 10 minutes after start and only if
  the last one is older than 24 hours; then once in 24 hours; after a
  failure again in 1 hour. "Check now" is always possible.
- The result is kept in the cache directory (`update.json`: `ETag`, latest
  version, release page, time).
- One release holds the files of both sides and each side knows the other's
  version from `Hello.app_version`, so the desktop also says when the
  connected phone's app is older than the latest release.

**Telling the user.** A banner in the desktop app with a button that opens
the release page, a line in `tether-cli self`, a row in the Android app's
settings. One notification for each new version on each side, never
repeated. No dialog, nothing at start.

**Installing**, by how Tetheron was installed:

| Installed as | Phase 1 | Phase 3 |
|---|---|---|
| AppImage | told, button opens the release page | **Update** downloads the new AppImage, verifies it, renames it over the old one (one `.old` copy is kept) and restarts the daemon when it is idle |
| `.deb` | told, button opens the release page | unchanged |
| Tarball (`install.sh`) | told, button opens the release page | unchanged |
| Android APK | told, row opens the release page | **Update** downloads the APK and hands it to the system installer, which asks the user and accepts only our signing key |

The daemon knows its kind of installation (`InstallKind`: `appimage` from
`$APPIMAGE`, `deb` when `dpkg` owns its executable, else `tarball` or
`other`).

**Phases.**

1. The check and the notice on both sides. No file is downloaded.
2. Origin of the files: CI signs `SHA256SUMS` with an Ed25519 key
   (`SHA256SUMS.minisig`, minisign format); the public key is compiled into
   the daemon. Nothing on the desktop is installed without a good signature
   and a matching checksum.
3. Installing for the AppImage and for Android, as in the table. A download
   starts on the user's click, not by itself. "Idle" for the daemon's
   restart means no call, file transfer, mirror, phone audio or webcam, and
   the desktop app closed.

## Consequences

### Positive

- A sideloaded phone app and an AppImage get an update path; every user
  learns about a release.
- No new process, no launcher, no directory of versions. At most one old
  copy of the AppImage is kept.
- With the switch off, the promise "nothing leaves the local network" holds
  as before; with it on, the one exception is named in the documentation.

### Negative / risks

- By default the daemon and the phone each make one request a day to
  GitHub, which sees the address and the version. The documents that say
  "nothing leaves the network" change to say so.
- The daemon gains an HTTPS client and uses the system's certificate store.
- `.deb` and tarball users still install by hand.
- The signing key is a new secret. If it is lost, releases signed with a
  new key are refused by installed daemons until the user updates by hand.
- GitHub limits unauthenticated requests to 60 an hour for one address; one
  request a day, with `304` answers not counted, stays far below it even
  behind a shared address.

## Alternatives considered

- **An apt, rpm or pacman repository**: the package manager would update
  the `.deb`. Decided against on 2026-12-04 (ADR-0008); not reopened here.
- **The check in the desktop app**: it is closed most of the time and
  `tether-cli` users would never be told.
- **A check at every start of the daemon**: a request at each boot for
  software that changes a few times a month.
- **A launcher with one directory per version** (the browser model): a
  large change to how the app is started and installed, for the one format
  where a rename does the same.
- **Replacing the files of a `.deb` or of the tarball from the daemon**:
  needs root and leaves the package database wrong. A button that runs
  `pkexec apt install ./file.deb` can be added later if users ask.
- **Only the desktop checks and tells the phone**: saves the phone's
  request, but a phone whose desktop is off or old would never learn.
- **Checksums without a signature**: proves nothing about a changed
  release.
- **Downloading by itself**: uses a metered connection without asking. Can
  become a setting later.

## Notes

The version numbers in `Hello.app_version` are informational and stay so:
no feature is switched on them (capabilities do that).
