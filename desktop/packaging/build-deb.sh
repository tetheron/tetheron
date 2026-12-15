#!/bin/sh
# Build the `tether` Debian package from the Cargo workspace.
#
# Usage: desktop/packaging/build-deb.sh [extra cargo-deb args]
# Output: desktop/target/debian/tether_<version>-1_<arch>.deb
#
# Requires: cargo, cargo-deb (`cargo install cargo-deb`), and the GTK/libadwaita
# development headers (`sudo apt install libgtk-4-dev libadwaita-1-dev libdbus-1-dev pkg-config`)
# plus GStreamer's (`libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev`) for the
# mirror window and the daemon's phone audio (tetherd feature `audio`).
set -eu

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
workspace_dir=$(CDPATH='' cd -- "$script_dir/.." && pwd)

if ! cargo deb --version >/dev/null 2>&1; then
    echo "cargo-deb is not installed; run: cargo install cargo-deb" >&2
    exit 1
fi

cd "$workspace_dir"
echo "==> cargo build --release --workspace"
cargo build --release --workspace
# The translations of the languages in po/LINGUAS, and the desktop entry and
# the metainfo with those translations merged in, under target/share.
echo "==> po/compile.sh"
po/compile.sh
echo "==> cargo deb -p tetherd --no-build $*"
cargo deb -p tetherd --no-build "$@"
