#!/bin/sh
# Build the release tarball for distributions without a Debian package
# (Fedora, Arch, ...): the three programs, the files the Debian package
# installs beside them, and tarball/install.sh.
#
# Usage: desktop/packaging/build-tarball.sh [--no-build]
# Output: desktop/target/tarball/tether-<version>-linux-<arch>.tar.gz
#
# --no-build packs the programs that are already in target/release/.
#
# The programs link to the GTK, libadwaita and glibc of the machine that
# builds them and need the same versions or newer where they run. Releases
# are built on Ubuntu 24.04 (glibc 2.39, GTK 4.14, libadwaita 1.5).
set -eu

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
workspace_dir=$(CDPATH='' cd -- "$script_dir/.." && pwd)
repo_dir=$(CDPATH='' cd -- "$workspace_dir/.." && pwd)

build=yes
for arg in "$@"; do
    case "$arg" in
        --no-build) build=no ;;
        *)
            echo "unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

cd "$workspace_dir"
if [ "$build" = yes ]; then
    echo "==> cargo build --release --workspace"
    cargo build --release --workspace
fi

# The version all crates inherit: the first `version = "..."` in Cargo.toml,
# under [workspace.package].
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
[ -n "$version" ] || {
    echo "cannot read the version from $workspace_dir/Cargo.toml" >&2
    exit 1
}
name="tether-$version-linux-$(uname -m)"
out_dir="$workspace_dir/target/tarball"
stage="$out_dir/$name"

rm -rf "$stage"
mkdir -p "$stage"

# put <mode> <source> <path in the tarball>
put() {
    mkdir -p "$stage/$(dirname -- "$3")"
    cp -- "$2" "$stage/$3"
    chmod "$1" "$stage/$3"
}

# The translations of the languages in po/LINGUAS, and the desktop entry and
# the metainfo with those translations merged in, under target/share.
echo "==> po/compile.sh"
po/compile.sh

gtk_data=crates/tether-gtk/data
for program in tetherd tether tether-cli; do
    [ -f "target/release/$program" ] || {
        echo "target/release/$program is missing; run without --no-build" >&2
        exit 1
    }
    put 755 "target/release/$program" "bin/$program"
done
put 755 packaging/tarball/install.sh install.sh
put 644 packaging/tarball/README.md README.md
put 644 packaging/systemd/tetherd.service lib/systemd/user/tetherd.service
put 644 packaging/dbus/org.tether.Daemon.service share/dbus-1/services/org.tether.Daemon.service
put 644 packaging/ufw/tether ufw/tether
put 755 packaging/webcam/tether-webcam-setup libexec/tether/tether-webcam-setup
put 644 packaging/webcam/org.tether.webcam-setup.policy share/polkit-1/actions/org.tether.webcam-setup.policy
put 644 target/share/applications/org.tether.Tether.desktop share/applications/org.tether.Tether.desktop
put 644 "$gtk_data/icons/hicolor/scalable/apps/org.tether.Tether.svg" share/icons/hicolor/scalable/apps/org.tether.Tether.svg
put 644 target/share/metainfo/org.tether.Tether.metainfo.xml share/metainfo/org.tether.Tether.metainfo.xml
for catalogue in target/share/locale/*/LC_MESSAGES/tether.mo; do
    [ -f "$catalogue" ] || continue
    put 644 "$catalogue" "${catalogue#target/}"
done
for file in 51-tether.lua 51-tether.conf README.md; do
    put 644 "packaging/wireplumber/$file" "share/doc/tether/wireplumber/$file"
done
put 644 "$repo_dir/LICENSE" share/doc/tether/LICENSE
put 644 "$repo_dir/NOTICE" share/doc/tether/NOTICE

# Every file install.sh expects must be in the tarball.
missing=$(sed -n '/^payload() {/,/^}/p' "$stage/install.sh" |
    awk '/^[0-9][0-9][0-9] /{print $2}' |
    while read -r path; do [ -e "$stage/$path" ] || echo "$path"; done)
[ -z "$missing" ] || {
    echo "install.sh lists files that are not in the tarball:" >&2
    echo "$missing" >&2
    exit 1
}

echo "==> $out_dir/$name.tar.gz"
tar -C "$out_dir" --mode=go-w --owner=0 --group=0 --numeric-owner --sort=name -czf "$out_dir/$name.tar.gz" "$name"
rm -rf "$stage"
