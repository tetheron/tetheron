# Desktop packaging

Everything needed to turn the Cargo workspace into the single Debian package
`tether`, into the tarball for distributions without one and into the
AppImage
([ADR-0008](../../docs/adr/0008-distribution.md)). The package metadata
lives in `[package.metadata.deb]` at the end of
[`../crates/tetherd/Cargo.toml`](../crates/tetherd/Cargo.toml); the files here
are the non-Rust assets and maintainer scripts it references.

| Path | Installed to | Purpose |
|---|---|---|
| `systemd/tetherd.service` | `/usr/lib/systemd/user/` | user unit, `Type=dbus`, restarts on failure, stops with the graphical session |
| `dbus/org.tether.Daemon.service` | `/usr/share/dbus-1/services/` | session-bus activation, delegates to the unit via `SystemdService=` |
| `ufw/tether` | `/etc/ufw/applications.d/tether` | `ufw` application profile `Tether` (7360/tcp, 7360/udp); conffile |
| `webcam/tether-webcam-setup` | `/usr/libexec/tether/` | creates the v4l2loopback device for "phone as webcam" (`load`, `persist`, `remove`; no other arguments); run as root by `tetherd` through `pkexec`, never at install time ([ADR-0019](../../docs/adr/0019-phone-as-webcam.md)) |
| `webcam/org.tether.webcam-setup.policy` | `/usr/share/polkit-1/actions/` | polkit action `org.tether.webcam-setup` for that script (administrator password every time) |
| `debian/postinst`, `prerm`, `postrm` | package control | enable/disable the user unit globally, `ufw app update`, cache refresh; never fail the install |
| `wireplumber/51-tether.lua`, `51-tether.conf`, `README.md` | `/usr/share/doc/tether/wireplumber/` | optional WirePlumber 0.4/0.5 drop-ins pinning the `hfp_hf` role and mSBC for call audio; documentation only, never copied into a config directory |
| `build-deb.sh` | - | `cargo build --release --workspace && po/compile.sh && cargo deb -p tetherd --no-build` |
| `../po/compile.sh` | `/usr/share/locale/<language>/LC_MESSAGES/tether.mo`, and the desktop entry and metainfo below | run by the three build scripts: compiles the languages in `po/LINGUAS` and merges them into the desktop entry and the metainfo, into `target/share` ([ADR-0021](../../docs/adr/0021-localisation.md)); with no language it copies the two files |
| `build-tarball.sh` | - | builds `target/tarball/tether-<version>-linux-<arch>.tar.gz` from the same files; `--no-build` skips `cargo build` |
| `tarball/install.sh` | tarball root, and `<prefix>/bin/tether-uninstall` | install script of the tarball: dependency check, install, update, uninstall |
| `tarball/README.md` | tarball root | short instructions |
| `tarball/test.sh` | - | installs a built tarball into a scratch directory with `DESTDIR`, checks the result, uninstalls and expects no file left; run by CI |
| `build-appimage.sh` | - | builds `target/appimage/Tetheron-<version>-<arch>.AppImage` and its `.zsync` file; `--no-build` skips `cargo build` |
| `appimage/AppRun` | AppImage root | entry point: chooses the program, sets Tetheron up for the user (`--install`, `--uninstall`) and installs the root-owned parts (`--install-system`) |
| `appimage/host-libraries.txt` | - | the libraries the AppImage takes from the system; everything else the programs need is bundled |
| `appimage/check-appimage.sh` | - | `ldd` over every bundled file, on this machine or with `--container` in a bare Ubuntu 24.04; run by the build and by CI |

Assets that come from the GTK crate (`../crates/tether-gtk/data/`): desktop entry
`org.tether.Tether.desktop`, scalable icon
`icons/hicolor/scalable/apps/org.tether.Tether.svg` and AppStream metainfo
`org.tether.Tether.metainfo.xml`. The binaries are `tetherd`, `tether` (GTK app,
from crate `tether-gtk`) and `tether-cli`.

## Building

```sh
sudo apt install libgtk-4-dev libadwaita-1-dev libdbus-1-dev pkg-config build-essential \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev
cargo install cargo-deb
desktop/packaging/build-deb.sh
sudo apt install ./desktop/target/debian/tether_*.deb
```

After installing on a machine with a running session:

```sh
systemctl --user daemon-reload
systemctl --user enable --now tetherd.service   # postinst already enabled it globally
sudo ufw allow Tether                           # if ufw is enabled; mDNS: sudo ufw allow mdns
tether-cli devices
```

Why one package: `cargo-deb` builds one `.deb` per crate and every user wants the
daemon, the app and the CLI together. The `tetherd` crate carries the metadata;
the other binaries are referenced by their `target/release/` paths, which
`cargo-deb` resolves across the workspace. If a distribution packager wants a
split (`tetherd`, `tether-gtk`, `tether-cli`), the assets list is the place to
start.

Checks worth running on a built package: `lintian tether_*.deb`,
`dpkg-deb -c tether_*.deb`, and `systemd-analyze --user verify
/usr/lib/systemd/user/tetherd.service` after installation.

## Tarball for Fedora, Arch and other distributions

```sh
desktop/packaging/build-tarball.sh          # or --no-build after build-deb.sh
tar -xzf desktop/target/tarball/tether-*.tar.gz && cd tether-*/
./install.sh --check                        # dependencies only
sudo ./install.sh                           # under /usr/local
sudo /usr/local/bin/tether-uninstall
```

`install.sh` does by hand what `dpkg` and the maintainer scripts do for the
`.deb`:

- It checks that the programs are built for this computer's processor and
  with `ldd -r` that they can start (missing
  libraries, glibc, GTK or libadwaita too old) and stops if not. It warns
  about missing run-time tools and GStreamer plug-ins and prints the `dnf` or
  `pacman` command. It never runs a package manager.
- It installs under `--prefix` (default `/usr/local`) and rewrites
  `/usr/bin/tetherd` in the unit and the D-Bus activation file. systemd
  reads `/usr/local/lib/systemd/user` and the session bus reads
  `/usr/local/share/dbus-1/services`.
- Three files ignore the prefix: `tether-webcam-setup` goes to
  `/usr/libexec/tether/` because `tetherd` has that path compiled in, the
  polkit action goes to `/usr/share/polkit-1/actions/`, and the ufw profile
  goes to `/etc/ufw/applications.d/` when that directory exists. The first
  two are skipped with a message when `/usr` is read-only.
- It runs `systemctl --global enable tetherd.service`, `restorecon` on the
  installed files where SELinux is in use, and the cache refreshes of
  `postinst`. None of these can fail the installation.
- It refuses to install while `/usr/bin/tetherd` from a package exists.
- `DESTDIR=<dir>` stages the files and skips everything that touches the
  running system. Use it to test changes without root.

The file list is the function `payload` in `install.sh`. `build-tarball.sh`
fails when a listed file is missing from the tarball. Keep `payload`, the
`put` lines in `build-tarball.sh` and the `assets` list of the `.deb` in
step. The Fedora and Arch package lists at the top of `install.sh` are
repeated in `tarball/README.md`, the top-level `README.md` and
`docs/how-to/install-desktop.md`. The names the programs show in their own
hints are in `../crates/tether-distro/src/lib.rs`.

## AppImage

```sh
desktop/packaging/build-appimage.sh         # or --no-build after build-deb.sh
desktop/packaging/appimage/check-appimage.sh --container desktop/target/appimage/Tetheron-*.AppImage
desktop/target/appimage/Tetheron-*.AppImage --help
```

The decisions are in the amendment of 2026-12-14 to ADR-0008. In short:

- The AppDir is put together by `build-appimage.sh` and packed with
  `appimagetool` and the static type 2 runtime. Both are pinned by version
  and SHA-256 at the top of the script.
- Bundled: GTK 4, libadwaita, the libraries only those need, GTK's settings
  schemas and the Adwaita symbolic icons. From the system: everything
  matched by `appimage/host-libraries.txt`, the GStreamer plug-ins, `adb`,
  Avahi, PipeWire, BlueZ.
- The programs and bundled libraries carry a relative run path
  (`$ORIGIN/../lib`, `$ORIGIN`). `AppRun` sets no `LD_LIBRARY_PATH`. For the
  app and `tether-cli` it appends the AppDir's `usr/share` to
  `XDG_DATA_DIRS` and sets `TETHER_APP`. For the daemon it sets
  `TETHER_CLI` to the launcher's `tether-cli`, which the daemon writes into
  its file manager entries; `--uninstall` removes those entries.
- `AppRun --install` writes user-level files only (list at the top of
  `AppRun`). All of them start
  `~/.local/share/tetheron-appimage/launch`, the one file that holds the
  AppImage's path. The app runs the same set-up at its first start and
  after the file moved or changed.
- The unit is `systemd/tetherd.service` with the launcher as the program,
  without `NoNewPrivileges` (the runtime mounts through the set-uid
  `fusermount`) and with `RestartPreventExitStatus=78`, the launcher's
  status for "the AppImage is gone".
- `sudo <AppImage> --install-system` copies the webcam helper, the polkit
  action and the ufw profile to the paths of the Debian package.
- `TETHERON_APPIMAGE_TEST_ROOT=<dir>` is for tests: system paths are looked
  up and written below `<dir>`, and `systemctl` and the session bus are
  left alone.

Keep the `put` lines of `build-appimage.sh` in step with the `assets` list
of the `.deb`.

## Architectures

The three build scripts package what `cargo build` made for the machine they
run on. Nothing is cross-compiled. The tarball and the AppImage carry the
name `uname -m` prints (`x86_64`, `aarch64`), and `cargo-deb` gives the
Debian package Debian's name for the Rust target (`amd64`, `arm64`).
Releases are built on an x86-64 runner and on a 64-bit ARM runner (ADR-0008,
amendment of 2026-12-27).

- `build-appimage.sh` has a pinned `appimagetool` and runtime for `x86_64`
  and `aarch64` and stops on any other machine.
- `tarball/install.sh` reads the machine field of the daemon's ELF header
  and refuses a tarball for another processor. `--skip-checks` installs it
  all the same, for staging with `DESTDIR`.

## Distribution

The `.deb`, the tarball and the AppImage are attached to GitHub releases of
`tetheron/tetheron`, for both architectures; there is no apt repository
(ADR-0008, amendments of 2026-12-04). CI writes `SHA256SUMS` over all of them
(`.github/scripts/release-checksums.sh`). The release steps are in
`docs/contributing/release-process.md`.

## Flatpak (M5)

Planned manifest: `org.tether.Tether`, runtime `org.gnome.Platform`,
`--share=network --socket=wayland --socket=fallback-x11 --socket=pulseaudio
--allow=bluetooth --system-talk-name=org.bluez --talk-name=org.freedesktop.Notifications
--system-talk-name=org.freedesktop.Avahi --device=all`, bundled `adb`. The daemon
in a sandbox is the open question; see the roadmap.
