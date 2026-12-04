# Desktop packaging

Everything needed to turn the Cargo workspace into the single Debian package
`tether` ([ADR-0008](../../docs/adr/0008-distribution.md)). The package metadata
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
| `build-deb.sh` | - | `cargo build --release --workspace && cargo deb -p tetherd --no-build` |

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

## Distribution

The `.deb` is attached to GitHub releases of `tetheron/tetheron`; there is no
apt repository (ADR-0008, amendment of 2026-12-04). The release steps are in
`docs/contributing/release-process.md`.

## Flatpak (M5)

Planned manifest: `org.tether.Tether`, runtime `org.gnome.Platform`,
`--share=network --socket=wayland --socket=fallback-x11 --socket=pulseaudio
--allow=bluetooth --system-talk-name=org.bluez --talk-name=org.freedesktop.Notifications
--system-talk-name=org.freedesktop.Avahi --device=all`, bundled `adb`. The daemon
in a sandbox is the open question; see the roadmap.
