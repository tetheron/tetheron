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

## Publishing an apt repository (stub, M6)

Users should be able to `apt install tether` and receive updates. Two tools do the
job; both produce a static tree that can be served by any HTTPS host (GitHub
Pages, an object store, a VPS).

### Option 1: `reprepro`

```sh
sudo apt install reprepro
mkdir -p apt/conf
cat > apt/conf/distributions <<'CONF'
Origin: Tether
Label: Tether
Codename: stable
Architectures: amd64 arm64
Components: main
Description: Tether, a Phone Link for Linux
SignWith: <GPG key id>
CONF
reprepro -b apt includedeb stable desktop/target/debian/tether_*.deb
# serve ./apt over HTTPS
```

Client side:

```sh
curl -fsSL https://<host>/apt/tether-archive-keyring.gpg | sudo tee /usr/share/keyrings/tether-archive-keyring.gpg >/dev/null
echo "deb [signed-by=/usr/share/keyrings/tether-archive-keyring.gpg] https://<host>/apt stable main" | sudo tee /etc/apt/sources.list.d/tether.list
sudo apt update && sudo apt install tether
```

### Option 2: `aptly`

```sh
aptly repo create -distribution=stable -component=main tether
aptly repo add tether desktop/target/debian/tether_*.deb
aptly publish repo -gpg-key=<key id> tether
# publishes to ~/.aptly/public; later releases: aptly repo add ... && aptly publish update stable
```

`aptly` is better at snapshots and multiple suites (`stable`, `testing`);
`reprepro` is simpler for one suite. Decide when CI automation is wired up (M6).

### Release flow to automate

1. Tag `vX.Y.Z`; CI builds the `.deb` (see `.github/workflows/desktop.yml`) and
   attaches it to the GitHub release.
2. A release job (M6) downloads the `.deb`, adds it to the repo with the tool
   above, signs with the archive key held as a CI secret (or signs offline), and
   pushes the static tree to the hosting branch/bucket.
3. The archive public key, its fingerprint and the `sources.list` line are
   published in the README; key rotation requires a new keyring package.

### Flatpak (M5)

Planned manifest: `org.tether.Tether`, runtime `org.gnome.Platform`,
`--share=network --socket=wayland --socket=fallback-x11 --socket=pulseaudio
--allow=bluetooth --system-talk-name=org.bluez --talk-name=org.freedesktop.Notifications
--system-talk-name=org.freedesktop.Avahi --device=all`, bundled `adb`. The daemon
in a sandbox is the open question; see the roadmap.
