#!/bin/sh
# Build the AppImage: one file with the three programs, GTK 4 and libadwaita
# and what only those need, and appimage/AppRun as its entry point.
#
# Usage: desktop/packaging/build-appimage.sh [--no-build]
# Output: desktop/target/appimage/Tetheron-<version>-<arch>.AppImage
#         and, when zsyncmake is installed, the .zsync file beside it
#
# --no-build packs the programs that are already in target/release/.
#
# Needs: patchelf, glib-compile-schemas, curl and sha256sum, and the GTK 4,
# libadwaita and Adwaita icon theme of the build machine. Uses
# desktop-file-validate, appstreamcli and zsyncmake when they are installed.
#
# The script downloads two tools, appimagetool and the AppImage runtime, at
# the versions pinned below, and refuses a file whose SHA-256 differs. They
# are kept in target/appimage/tools. To use copies of your own, set
# APPIMAGETOOL and APPIMAGE_RUNTIME to their paths; the hashes are checked
# all the same.
#
# The AppImage is for the processor of the build machine: x86_64 or aarch64
# (`uname -m`). Nothing is cross-compiled.
#
# What is bundled and what the system must provide is decided by
# appimage/host-libraries.txt. Releases are built on Ubuntu 24.04, so the
# AppImage needs glibc 2.39, GLib 2.80 and GStreamer 1.24 or newer where it
# runs (docs/adr/0008-distribution.md, amendments of 2026-12-14 and
# 2026-12-27).
set -eu

# Pinned tools: one version, and one file with its own hash for each
# architecture. The hashes are the ones GitHub lists for the release assets,
# observed on 2026-12-14 (x86_64) and 2026-12-27 (aarch64).
APPIMAGETOOL_VERSION=1.9.1
APPIMAGETOOL_SHA256_x86_64=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
APPIMAGETOOL_SHA256_aarch64=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158
RUNTIME_VERSION=20251108
RUNTIME_SHA256_x86_64=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
RUNTIME_SHA256_aarch64=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444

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

die() {
    echo "error: $*" >&2
    exit 1
}

# The names appimagetool, the runtime and our own file use for the
# architecture are the ones `uname -m` prints.
arch=$(uname -m)
case "$arch" in
    x86_64)
        APPIMAGETOOL_SHA256=$APPIMAGETOOL_SHA256_x86_64
        RUNTIME_SHA256=$RUNTIME_SHA256_x86_64
        ;;
    aarch64)
        APPIMAGETOOL_SHA256=$APPIMAGETOOL_SHA256_aarch64
        RUNTIME_SHA256=$RUNTIME_SHA256_aarch64
        ;;
    *) die "no appimagetool and runtime are pinned for $arch (x86_64 and aarch64 have them)" ;;
esac

# Where AppImageUpdate and similar tools look for a newer file: the release's
# file for the same architecture.
UPDATE_INFORMATION="gh-releases-zsync|tetheron|tetheron|latest|Tetheron-*-$arch.AppImage.zsync"

for tool in patchelf glib-compile-schemas curl sha256sum ldd; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool is not installed"
done

cd "$workspace_dir"
if [ "$build" = yes ]; then
    echo "==> cargo build --release --workspace"
    cargo build --release --workspace
fi

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
[ -n "$version" ] || die "cannot read the version from $workspace_dir/Cargo.toml"

out_dir="$workspace_dir/target/appimage"
tools_dir="$out_dir/tools"
appdir="$out_dir/Tetheron.AppDir"
output="$out_dir/Tetheron-$version-$arch.AppImage"
mkdir -p "$tools_dir"

# --- Tools ----------------------------------------------------------------------

# fetch <url> <sha256> <file>: download unless a file with that hash is
# there. A file with another hash is never used.
fetch() {
    if [ -f "$3" ] && echo "$2  $3" | sha256sum -c --status; then
        return 0
    fi
    echo "==> download $1"
    rm -f -- "$3" "$3.part"
    curl -fsSL --retry 3 -o "$3.part" "$1"
    echo "$2  $3.part" | sha256sum -c --status || {
        rm -f -- "$3.part"
        die "SHA-256 of $1 is not $2"
    }
    mv -- "$3.part" "$3"
}

# verify <sha256> <file>, for tools given through the environment.
verify() {
    echo "$1  $2" | sha256sum -c --status || die "SHA-256 of $2 is not $1"
}

if [ -n "${APPIMAGETOOL:-}" ]; then
    appimagetool=$APPIMAGETOOL
    verify "$APPIMAGETOOL_SHA256" "$appimagetool"
else
    appimagetool="$tools_dir/appimagetool-$APPIMAGETOOL_VERSION-$arch.AppImage"
    fetch "https://github.com/AppImage/appimagetool/releases/download/$APPIMAGETOOL_VERSION/appimagetool-$arch.AppImage" \
        "$APPIMAGETOOL_SHA256" "$appimagetool"
fi
if [ -n "${APPIMAGE_RUNTIME:-}" ]; then
    runtime=$APPIMAGE_RUNTIME
    verify "$RUNTIME_SHA256" "$runtime"
else
    runtime="$tools_dir/runtime-$RUNTIME_VERSION-$arch"
    fetch "https://github.com/AppImage/type2-runtime/releases/download/$RUNTIME_VERSION/runtime-$arch" \
        "$RUNTIME_SHA256" "$runtime"
fi
chmod 755 "$appimagetool"

# --- AppDir: programs and data ----------------------------------------------------

rm -rf "$appdir"
mkdir -p "$appdir/usr/lib"

# put <mode> <source> <path in the AppDir>
put() {
    mkdir -p "$appdir/$(dirname -- "$3")"
    cp -- "$2" "$appdir/$3"
    chmod "$1" "$appdir/$3"
}

# The translations of the languages in po/LINGUAS, and the desktop entry and
# the metainfo with those translations merged in, under target/share.
echo "==> po/compile.sh"
po/compile.sh

gtk_data=crates/tether-gtk/data
for program in tetherd tether tether-cli; do
    [ -f "target/release/$program" ] || die "target/release/$program is missing; run without --no-build"
    put 755 "target/release/$program" "usr/bin/$program"
done
put 755 packaging/appimage/AppRun AppRun
# The files of the Debian package. AppRun's --install and --install-system
# take them from here.
put 644 packaging/systemd/tetherd.service usr/lib/systemd/user/tetherd.service
put 644 packaging/dbus/org.tether.Daemon.service usr/share/dbus-1/services/org.tether.Daemon.service
put 644 packaging/ufw/tether usr/share/tetheron/ufw/tether
put 755 packaging/webcam/tether-webcam-setup usr/libexec/tether/tether-webcam-setup
put 644 packaging/webcam/org.tether.webcam-setup.policy usr/share/polkit-1/actions/org.tether.webcam-setup.policy
put 644 target/share/applications/org.tether.Tether.desktop usr/share/applications/org.tether.Tether.desktop
put 644 "$gtk_data/icons/hicolor/scalable/apps/org.tether.Tether.svg" usr/share/icons/hicolor/scalable/apps/org.tether.Tether.svg
put 644 target/share/metainfo/org.tether.Tether.metainfo.xml usr/share/metainfo/org.tether.Tether.metainfo.xml
# Tetheron's own translations. The programs look for them in ../share/locale
# seen from usr/bin. The text of GTK and libadwaita themselves (file dialogs,
# shortcuts) is not bundled: the bundled libraries read it from the system's
# /usr/share/locale, where it is when the system has GTK 4 (ADR-0021).
for catalogue in target/share/locale/*/LC_MESSAGES/tether.mo; do
    [ -f "$catalogue" ] || continue
    put 644 "$catalogue" "usr/${catalogue#target/}"
done
for file in 51-tether.lua 51-tether.conf README.md; do
    put 644 "packaging/wireplumber/$file" "usr/share/doc/tether/wireplumber/$file"
done
put 644 "$repo_dir/LICENSE" usr/share/doc/tether/LICENSE
put 644 "$repo_dir/NOTICE" usr/share/doc/tether/NOTICE
put 644 packaging/appimage/host-libraries.txt usr/share/tetheron/host-libraries.txt
mkdir -p "$appdir/usr/share/tetheron"
echo "$version" >"$appdir/usr/share/tetheron/version"

# What the AppImage format wants at the top: the desktop entry and the icon.
cp -- "$appdir/usr/share/applications/org.tether.Tether.desktop" "$appdir/org.tether.Tether.desktop"
cp -- "$appdir/usr/share/icons/hicolor/scalable/apps/org.tether.Tether.svg" "$appdir/org.tether.Tether.svg"
ln -s org.tether.Tether.svg "$appdir/.DirIcon"
# appimagetool looks for the AppStream file under its older name.
ln -s org.tether.Tether.metainfo.xml "$appdir/usr/share/metainfo/org.tether.Tether.appdata.xml"

# --- AppDir: libraries --------------------------------------------------------------

# Whether the system provides the library with this soname.
is_host_library() {
    while read -r pattern; do
        case "$pattern" in
            '' | '#'*) continue ;;
        esac
        # shellcheck disable=SC2254
        case "$1" in
            $pattern) return 0 ;;
        esac
    done <"$script_dir/appimage/host-libraries.txt"
    return 1
}

# soname and path of everything the programs load on this machine.
resolved="$out_dir/resolved.txt"
for program in tetherd tether tether-cli; do
    ldd "target/release/$program"
done | awk '$2 == "=>" && $3 ~ /^\// {print $1, $3}' | sort -u >"$resolved"
if ldd target/release/tether | grep -q 'not found'; then
    die "the build machine lacks a library that target/release/tether needs"
fi

needed_of() {
    patchelf --print-needed "$1"
}

# Breadth first from the programs, through bundled libraries only.
queue="$out_dir/queue.txt"
seen="$out_dir/seen.txt"
: >"$seen"
for program in tetherd tether tether-cli; do
    needed_of "target/release/$program"
done | sort -u >"$queue"
while [ -s "$queue" ]; do
    next="$out_dir/next.txt"
    : >"$next"
    while read -r soname; do
        grep -qxF "$soname" "$seen" && continue
        echo "$soname" >>"$seen"
        is_host_library "$soname" && continue
        path=$(awk -v s="$soname" '$1 == s {print $2; exit}' "$resolved")
        [ -n "$path" ] || die "cannot find $soname on the build machine"
        cp -L -- "$path" "$appdir/usr/lib/$soname"
        chmod 644 "$appdir/usr/lib/$soname"
        needed_of "$path" >>"$next"
    done <"$queue"
    sort -u "$next" >"$queue"
done
rm -f -- "$queue" "$seen" "$out_dir/next.txt" "$resolved"

# The programs find the bundled libraries by a path relative to themselves,
# and the libraries find each other. No LD_LIBRARY_PATH: it would reach the
# programs the daemon starts (adb, pkexec) and the system's plug-ins.
for program in tetherd tether tether-cli; do
    # shellcheck disable=SC2016
    patchelf --set-rpath '$ORIGIN/../lib' "$appdir/usr/bin/$program"
done
for library in "$appdir"/usr/lib/*.so*; do
    [ -f "$library" ] || continue
    # shellcheck disable=SC2016
    patchelf --set-rpath '$ORIGIN' "$library"
done

# The licence texts of the bundled libraries, where the build machine is a
# Debian system.
if command -v dpkg-query >/dev/null 2>&1; then
    for library in "$appdir"/usr/lib/*.so*; do
        [ -f "$library" ] || continue
        soname=$(basename -- "$library")
        package=$(dpkg-query -S "*/$soname" 2>/dev/null | head -n 1 | cut -d: -f1) || true
        [ -n "$package" ] || continue
        copyright="/usr/share/doc/$package/copyright"
        [ -f "$copyright" ] || continue
        put 644 "$copyright" "usr/share/doc/tether/third-party/$package.copyright"
    done
fi

# --- AppDir: what GTK reads at run time ------------------------------------------------

# GTK's own settings schemas (file chooser, colour chooser, emoji), for
# systems without GTK 4. AppRun puts usr/share at the end of XDG_DATA_DIRS.
schemas=0
for schema in /usr/share/glib-2.0/schemas/org.gtk.gtk4.Settings.*.gschema.xml; do
    [ -f "$schema" ] || continue
    put 644 "$schema" "usr/share/glib-2.0/schemas/$(basename -- "$schema")"
    schemas=$((schemas + 1))
done
[ "$schemas" -gt 0 ] || die "GTK 4's settings schemas are not in /usr/share/glib-2.0/schemas"
glib-compile-schemas --strict "$appdir/usr/share/glib-2.0/schemas"

# The Adwaita icons the widgets use, for desktops with another icon theme
# installed. Cursors and the fixed-size bitmaps are left out.
adwaita=/usr/share/icons/Adwaita
[ -f "$adwaita/index.theme" ] || die "the Adwaita icon theme is not installed"
mkdir -p "$appdir/usr/share/icons/Adwaita"
cp -- "$adwaita/index.theme" "$appdir/usr/share/icons/Adwaita/"
for part in symbolic symbolic-up-to-32 scalable; do
    [ -d "$adwaita/$part" ] || continue
    cp -R -- "$adwaita/$part" "$appdir/usr/share/icons/Adwaita/"
done
if [ -f /usr/share/icons/hicolor/index.theme ]; then
    put 644 /usr/share/icons/hicolor/index.theme usr/share/icons/hicolor/index.theme
fi
chmod -R u+rwX,go+rX,go-w "$appdir"

# --- Checks --------------------------------------------------------------------------

sh -n "$appdir/AppRun"
if command -v desktop-file-validate >/dev/null 2>&1; then
    echo "==> desktop-file-validate"
    desktop-file-validate "$appdir/org.tether.Tether.desktop"
fi
if command -v appstreamcli >/dev/null 2>&1; then
    echo "==> appstreamcli validate"
    appstreamcli validate --no-net "$appdir/usr/share/metainfo/org.tether.Tether.metainfo.xml"
fi
"$script_dir/appimage/check-appimage.sh" "$appdir"

# --- Image ---------------------------------------------------------------------------

rm -f -- "$output" "$output.zsync"
echo "==> appimagetool $APPIMAGETOOL_VERSION, runtime $RUNTIME_VERSION"
# appimagetool is an AppImage itself; unpacking it needs no FUSE. It writes
# the .zsync file into the current directory.
(
    cd "$out_dir"
    ARCH=$arch APPIMAGE_EXTRACT_AND_RUN=1 "$appimagetool" \
        --runtime-file "$runtime" \
        --comp zstd \
        --updateinformation "$UPDATE_INFORMATION" \
        "$appdir" "$output"
)
chmod 755 "$output"
rm -rf "$appdir"

if [ -f "$output.zsync" ]; then
    echo "==> $output.zsync"
else
    echo "note: no .zsync file was written (zsyncmake is not installed)"
fi
echo "==> $output"
