# ADR-0008: Distribution: sideload + own F-Droid repo; `.deb` first, Flatpak later

- Status: accepted (amended twice on 2026-12-04, on 2026-12-14 and on 2026-12-27)
- Date: 2026-11-08
- Deciders: maintainer
- Tags: `packaging`, `android`, `linux`, `release`

## Context

**Android.** Tether needs permissions and behaviours that Google Play policy
either forbids for a non-default-handler app or gates behind a declaration
review: `READ_SMS`/`RECEIVE_SMS`/`SEND_SMS` and `READ_CALL_LOG` outside the
default-handler role (Phone Link is allowed as an OEM/partner exception),
`MANAGE_EXTERNAL_STORAGE` for the file explorer and photo deletion,
`QUERY_ALL_PACKAGES` for the app list and icons, `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`,
and a second entry point designed to be run as shell (ADR-0007). Play would
also force Play App Signing and a developer account. Sideloading is the only
honest route and it is what the project's target users already do.

F-Droid's main repository is attractive (reproducible builds, trust) but has lead
times of days to weeks per release and strict dependency rules; we use only
FOSS dependencies (Wire, CameraX, ZXing, kotlinx, Compose) so inclusion is
possible later, but it must not gate releases. The F-Droid client supports
**third-party repositories** added by URL or QR, with signed indexes and automatic
updates, which gives us an update channel without a store.

**Linux.** The target is the Debian/Ubuntu family (Mint 22.2 = Ubuntu 24.04 base:
GTK 4.14, libadwaita 1.5; Debian 13 has newer). A `.deb` is what those users
install, and it is the only format that can ship a systemd *user* unit, a D-Bus
activation file, a `ufw` application profile and a dependency on the distro's
`avahi-daemon` and `adb` without the user configuring anything. `cargo-deb`
builds it from Cargo metadata with no `debian/` boilerplate.

Flatpak is the right long-term format for the GTK app, but the daemon is awkward
in a sandbox today: it must own a session bus name, talk to Avahi and BlueZ,
spawn `adb`, mount FUSE in M5, and be started by systemd/D-Bus activation outside
the portal model. Doing that well is a milestone of its own (M5). Snap is disabled
on Mint by default; AppImage cannot install unit/D-Bus files.

A Launchpad PPA requires source packages built on Launchpad, i.e. vendoring every
crate and a `debian/rules` that drives Cargo offline, which is substantial
maintenance for no user-visible gain over a self-hosted apt repository of binary
`.deb`s served over HTTPS with our own signing key.

## Decision

- **Android:** release APKs are **sideloaded**. They are attached to GitHub
  Releases and published in a **Tether-run F-Droid repository** (`fdroidserver`,
  signed index, repo URL and QR in the README). Never Google Play. Submission to
  F-Droid's main repository is welcome later but not a release gate. APKs are
  signed with a project key whose certificate fingerprint is published so users
  can verify.
- **Linux:** one Debian package **`tether`** built by `cargo-deb` from the
  `tetherd` crate's metadata, containing `tetherd`, `tether`, `tether-cli`,
  `tetherd.service` (user unit), `org.tether.Daemon.service` (D-Bus activation),
  the `ufw` application profile, desktop entry, icon and AppStream metainfo.
  `Depends: libgtk-4-1, libadwaita-1-0, avahi-daemon, adb` (+ `$auto` shared
  libs); `Recommends: ufw`. Published via GitHub Releases and a self-hosted **apt
  repository** (`reprepro` or `aptly`, see `desktop/packaging/README.md`).
  Supported: Ubuntu 24.04+ and derivatives, Debian 13+.
- **Flatpak** for the GTK app (and, if feasible, the daemon) in M5; a PPA only if
  a contributor wants to maintain it. No Snap, no AppImage.
- Versions: one `vX.Y.Z` tag produces both the APK and the `.deb`; the protocol
  version is independent (ADR-0002).

## Consequences

### Positive

- No store policy can block a feature; releases are as fast as CI.
- The `.deb` integrates with the system exactly as a distro package would (unit,
  D-Bus, firewall profile, dependencies) and can be removed cleanly.
- The F-Droid repo gives Android users automatic updates with a FOSS client.

### Negative / risks

- Sideloading means users must allow "Install unknown apps" and, on Android 13+,
  "Allow restricted settings" for notification access. Mitigation:
  `docs/how-to/set-up-android-permissions.md` and in-app detection of those states.
- We hold the APK signing key and the apt/F-Droid repo keys; losing them means a
  new app identity. Mitigation: offline backup, documented in the release runbook
  (M6).
- Only Debian-family Linux is supported in M1; Fedora/Arch users must build from
  source until Flatpak (M5). Accepted per the project's target.
- `cargo-deb` cannot express everything `dh` can (e.g. user-unit enablement), so
  we ship hand-written `postinst`/`prerm`. Mitigation: scripts are minimal,
  idempotent and never fail the install.

## Alternatives considered

- **Google Play**: policy-incompatible permissions and shell entry point.
  Rejected.
- **F-Droid main repo only**: release latency and no control over timing.
  Rejected as the sole channel; welcome as an addition.
- **Flatpak first**: daemon/systemd/Avahi/BlueZ/adb/FUSE integration is not
  sandbox-friendly yet. Deferred to M5.
- **Launchpad PPA**: source-build requirement and crate vendoring maintenance.
  Deferred unless a maintainer appears.
- **Snap / AppImage**: unit and D-Bus activation files cannot be installed;
  Snap is off by default on Mint. Rejected.
- **Separate `tetherd`, `tether-gtk`, `tether-cli` packages**: more correct for a
  distro, but every user wants all three and `cargo-deb` builds one package per
  crate; a split can happen when a distro packager asks for it.

## Amendment (2026-12-04): GitHub releases only, for now

The project does not run an F-Droid repository or an apt repository, and
neither is planned for the next releases. Both were part of this decision and
neither was built.

- **Android:** the signed APK is attached to GitHub releases of
  `tetheron/tetheron`. Installing it from the desktop with `adb install` is the
  recommended route, since the desktop package depends on `adb` and the same
  USB debugging set-up serves the enhanced tier. Still never Google Play.
- **Linux:** the `.deb` is attached to the same GitHub release. Flatpak
  remains planned.

Running our own repositories means keeping signing keys and an index online
and current for every release. That is not worth it for a project of this
size yet; the question can be reopened when there are users asking for
automatic updates.

## Amendment (2026-12-04): a tarball with an install script for other distributions

The decision left Fedora and Arch users to build from source until the
Flatpak. Building needs the Rust toolchain and the development headers, and
it leaves the unit, the D-Bus activation file, the polkit action and the
desktop entry for the user to place by hand.

- **Linux:** each release also carries
  `tether-<version>-linux-x86_64.tar.gz`: the three release programs that go
  into the `.deb`, the same data files, and `install.sh`
  (`desktop/packaging/build-tarball.sh`, `desktop/packaging/tarball/`).
- The script installs under `/usr/local`, enables the user unit globally and
  installs a copy of itself as `tether-uninstall`. It checks dependencies
  and prints the `dnf` or `pacman` command. It does not run a package
  manager.
- The `.deb` stays the supported form for the Debian family. The tarball is
  offered for Fedora 40 and newer and for Arch Linux, untested by the
  project at the time of writing.

Considered and not chosen:

- **An RPM and a PKGBUILD.** They would declare dependencies and remove
  cleanly through the package manager. Each needs a build and a test
  environment the project does not have, and an RPM is tied to a Fedora
  release. A tarball covers both families with one artefact. Either can be
  added when someone maintains it.
- **Installing dependencies from the script.** A script run as root that
  calls `dnf` or `pacman` with a list that may be out of date is harder to
  trust and to debug than a command the user reads and runs.
- **Static or bundled libraries.** GTK and GStreamer have to match the
  desktop's own. The tarball links to the system's libraries and requires
  versions at least as new as those of the build machine (Ubuntu 24.04:
  glibc 2.39, GTK 4.14, libadwaita 1.5).

Consequences: files under `/usr/local` are not tracked by a package manager,
so updates and removal go through the script. The webcam helper and the
polkit action must still go to `/usr`, because the daemon and polkit look
there. On systems with a read-only `/usr` they are not installed and the
virtual camera cannot be created. The app's and the daemon's hints for
missing packages have to know three sets of package names; they take them
from the crate `tether-distro`, which reads `/etc/os-release`.

## Amendment (2026-12-14): an AppImage

The decision rejected an AppImage because it cannot install a systemd unit
or a D-Bus activation file. That holds for the system directories only. A
user's own directories take both, and users asked for one file that runs on
distributions without a package (issue 15).

- **Linux:** each release also carries `Tetheron-<version>-x86_64.AppImage`
  and its `.zsync` file (`desktop/packaging/build-appimage.sh`,
  `desktop/packaging/appimage/`). The `.deb` stays the supported form for
  the Debian family, and the tarball stays.

**Tooling.** The AppDir is built by the script itself and packed with
`appimagetool` 1.9.1 and the static type 2 runtime 20251108. Both are
downloaded at a pinned version and refused unless their SHA-256 matches the
value in the script. zstd compression, default block size. linuxdeploy with
its GTK plug-in was not chosen: the plug-in forces the X11 backend and a
theme and puts the bundle's directories in front of the system's in the
environment, and its library list cannot express the rule of the next
paragraph. Tools that bundle the C library too (sharun) cannot load plug-ins
of the system.

**What is bundled.** GTK 4, libadwaita and the libraries only those two
need (about 45 files), GTK's settings schemas and the Adwaita symbolic
icons. Everything else comes from the system: the C library, the graphics,
X11, Wayland, font and audio libraries, and GLib, GStreamer, gdk-pixbuf,
cairo and pango. The last group is the system's because GStreamer plug-ins
and image loaders of the system are loaded into the programs, and a process
can hold one copy of each. The list is
`desktop/packaging/appimage/host-libraries.txt`.
GStreamer plug-ins are not bundled. An H.264 decoder in the file would
carry FFmpeg and a patent question that distributions answer differently,
hardware decoders have to match the system's drivers, and the daemon needs
the system's PipeWire and v4l2 plug-ins anyway. `adb` stays a program of
the system, as in the packages.
The bundled libraries find each other through a relative run path. The
entry point sets no `LD_LIBRARY_PATH`, so programs the daemon starts and
plug-ins of the system see their own libraries.

**Where it runs.** Built on Ubuntu 24.04, the file needs glibc 2.39, GLib
2.80 and GStreamer 1.24 or newer: Ubuntu 24.04, Debian 13, Fedora 40,
openSUSE Leap 16, Arch Linux. What it saves a user is root rights, the GTK 4
and libadwaita packages, and a package format. It does not reach older
distributions. That would need GTK built from source on an older base.

**Three programs.** `AppRun` starts the app by default, the daemon with
`daemon` and the command-line tool with `cli` as first argument, and it
looks at the name it was called by (`tetherd`, `tether-cli`).

**Set-up without root.** `--install` writes, in the user's directories, the
unit, the D-Bus activation file, the menu entry, the icon and links
`tether` and `tether-cli` in `~/.local/bin`, enables the unit, starts the
daemon, and tells the session bus to read its service files again
(`dbus-broker`). All of these start one launcher script in
`~/.local/share/tetheron-appimage/`, the only file that holds the path of
the AppImage. Nothing refers to the mount point.
The app does the set-up by itself at its first start. Without it the app
finds no daemon and can do nothing, and a file started by double click
gives nobody a place to answer a question. The files are few, all in the
home directory, and `--uninstall` removes them.
`TETHERON_APPIMAGE_NO_INTEGRATION=1` switches the automatic set-up off.

- *Moved or replaced file.* The set-up records the file's path, size and
  modification time. When the app starts and they differ, it writes the
  launcher again and restarts the daemon.
- *Deleted file.* A running daemon keeps running, since the kernel keeps
  the open file. At the next start the launcher finds no file, removes the
  whole set-up and exits with status 78, which the unit does not restart.
  Deleting the AppImage is therefore enough to uninstall.
- *A package or the tarball installed as well.* User files would take
  precedence over the system's, so `--install` refuses, the app does not
  set itself up, and it tells the user through a notification.
- *No FUSE.* With `--appimage-extract-and-run` the set-up records that, and
  the launcher starts the programs the same way.
- *The unit.* It is the packages' unit without `NoNewPrivileges`, because
  the runtime mounts the image through the set-uid `fusermount`.

**Parts that need root.** The webcam helper and its polkit action must be
owned by root in `/usr`: `sudo <AppImage> --install-system` copies them,
and the ufw profile where ufw is installed. Without that step the webcam
works only with a virtual camera that already exists. A helper in the home
directory, run through `pkexec`, was rejected: any program of the user
could change what root runs. The WirePlumber drop-ins are documentation in
all forms of the package.

**Updates.** The file carries the update information
`gh-releases-zsync|tetheron|tetheron|latest|Tetheron-*-x86_64.AppImage.zsync`,
and `appimagetool` writes the `.zsync` file. The app does not update
itself.

**Checks.** The build validates the desktop entry and the AppStream
metainfo and runs `ldd` over every bundled file.
`check-appimage.sh --container` repeats that in a bare Ubuntu 24.04 that
has only the system's part, and starts the three programs. CI runs it for
every change. A package that does not start does not ship.

Consequences and open points:

- The app writes the path of its own program into the autostart entry and
  into pinned app entries. Inside an AppImage that path is below the mount
  point. Until the app takes the path from `TETHER_APP`, which `AppRun`
  sets, `AppRun` corrects such entries at every start of the daemon and of
  the app.
- Mixing a bundled GTK with plug-ins of the system leaves one risk: a
  plug-in that needs a newer version of a bundled library than the one in
  the file. The libraries that plug-ins commonly share are therefore on the
  system's side of the list.
- The AppImage was tested on Linux Mint 22.2 and in an Ubuntu 24.04
  container, not on Fedora, Arch Linux or openSUSE.

## Amendment (2026-12-27): builds for 64-bit ARM

Every desktop file of a release was built for x86-64. A user with Arch
Linux on an Apple silicon laptop asked for files to download (issue 40).
Such computers are no longer rare: Apple silicon with Asahi Linux, laptops
with Snapdragon processors, the larger single-board computers. Building
from source was the only route for them.

- **Linux:** each release also carries `tether_<version>-1_arm64.deb`,
  `tether-<version>-linux-aarch64.tar.gz`,
  `Tetheron-<version>-aarch64.AppImage` and its `.zsync` file. They hold
  the same programs and files as the x86-64 ones.

**How they are built.** On GitHub's hosted 64-bit ARM runner
(`ubuntu-24.04-arm`), by the same jobs and the same scripts as the x86-64
files: the `check` and the `package` job of the Desktop workflow run once on
each architecture. The base is the same Ubuntu 24.04, so the requirements
are the same on both: glibc 2.39, GTK 4.14 and libadwaita 1.5 for the
package and the tarball, glibc 2.39, GLib 2.80 and GStreamer 1.24 for the
AppImage. A tag attaches files to the release only when both architectures
were built, so a release never has files for one of them alone.

**Names.** The Debian package carries Debian's name for the architecture,
`arm64`, which `cargo-deb` takes from the Rust target. The tarball and the
AppImage carry the kernel's name, `aarch64`, as their x86-64 counterparts
carry `x86_64`: it is what `uname -m` prints and what the AppImage tools
and update information use.

**AppImage tools.** `appimagetool` 1.9.1 and the runtime 20251108 are
published for `aarch64` in the same releases. `build-appimage.sh` pins one
SHA-256 for each architecture, chooses by `uname -m` and stops on any other
machine. The update information names the `.zsync` file of the file's own
architecture.

**The wrong tarball.** With two tarballs, a user can unpack the one for the
other processor. `ldd` says nothing useful about such programs, so the
dependency check passed and the script installed programs that could not
start. `install.sh` now reads the machine field of the daemon's ELF header,
refuses a tarball for another processor and names the one to download.
`--skip-checks` installs it all the same, for somebody who stages the files
for another machine. The other two forms need nothing: `apt` refuses a
package of a foreign architecture, and an AppImage for another processor
does not start.

Considered and not chosen:

- **Cross-compiling on the x86-64 runner.** The programs link to GTK,
  libadwaita and GStreamer, and the packaging reads the libraries of the
  machine it runs on (`cargo-deb` for the package's dependencies, `ldd` and
  `patchelf` for the AppImage). A cross build needs an ARM copy of all of
  them beside the x86-64 one and a second path through every script, and it
  can neither run the tests nor start what it built.
- **Emulation on the x86-64 runner (QEMU).** The scripts would stay the
  same, at many times the build time, and tests under emulation prove less
  than tests on the processor. The hosted ARM runner costs a public
  repository nothing.
- **32-bit ARM.** GitHub hosts no runner for it and nobody asked.

Consequences and open points:

- The Desktop workflow runs each of its two build jobs twice. The runs are
  parallel, so a change waits about as long as before.
- The project has no ARM computer. The ARM files are built, unit-tested and
  packaged on ARM in CI, the install script's test runs there, and the
  three programs are started there, the AppImage also in a bare Ubuntu
  24.04 container. Nothing more: nobody has paired a phone with them or
  seen their windows. The supported platforms page says so until a user
  reports. A user did on 2026-12-31 (issue 40): on an Apple M1 Pro with
  16 KiB pages, Aurora Fedora Remix 45 and GNOME on Wayland, the tarball
  and the AppImage install and start, and pairing and the features that
  need no adb work with a Motorola phone. The user later reported that the
  enhanced tier works too, without naming its parts; call audio over
  Bluetooth was not tried.
- The order of H.264 decoders is unchanged. On ARM boards with a stateless
  V4L2 decoder `v4l2slh264dec` is tried, and the software decoders are the
  fall-back, as on x86-64 without VA-API. Decoders of other kinds
  (`v4l2h264dec` on a Raspberry Pi 4) are not in the list; adding one needs
  somebody who can test it.
- Linux on Apple silicon runs with pages of 16 KiB. The ARM programs, the
  AppImage runtime and Ubuntu's ARM libraries that the AppImage bundles
  have their segments aligned to 64 KiB, the default of the ARM toolchain,
  so the page size is no obstacle (`readelf -l` on the files CI built).
- The AUR package `tetheron-bin`, maintained outside the project, is for
  x86-64. Its maintainer can add `aarch64` from the new tarball.
- If GitHub stops offering the ARM runner to public repositories, the ARM
  files have to be built another way or dropped.
