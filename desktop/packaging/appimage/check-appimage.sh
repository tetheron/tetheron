#!/bin/sh
# Check that nothing in the AppImage misses a shared library.
#
# Usage: check-appimage.sh <AppDir or .AppImage>
#        check-appimage.sh --container <AppDir or .AppImage>
#
# Without --container the check runs on this machine: ldd over every program
# and library in the AppDir, and "not found" is an error. A build machine
# has all of GTK installed, so this proves little more than that the bundle
# is complete in itself.
#
# With --container the same check runs in a bare Ubuntu 24.04 that has only
# the packages listed below: the base that appimage/host-libraries.txt
# expects from every system, without GTK 4 and libadwaita. Then the three
# programs must print their version or help. Needs docker or podman
# (CONTAINER_RUNTIME chooses) and network access for apt.
#
# A package that does not start must not ship: CI runs both forms.
set -eu

# Ubuntu 24.04 packages that stand for "what the system provides".
HOST_PACKAGES="libglib2.0-0t64 libgstreamer1.0-0 libgstreamer-plugins-base1.0-0 libgstreamer-gl1.0-0 \
libgdk-pixbuf-2.0-0 libcairo2 libcairo-gobject2 libpango-1.0-0 libpangocairo-1.0-0 libpangoft2-1.0-0 \
libepoxy0 libpng16-16t64 libfontconfig1 libfreetype6 libharfbuzz0b libfribidi0 \
libx11-6 libxext6 libxi6 libxrandr2 libxcursor1 libxfixes3 libxdamage1 libxinerama1 libxrender1 \
libwayland-client0 libwayland-cursor0 libwayland-egl1 libxkbcommon0 libegl1 libgl1 \
libsystemd0 libudev1 libzstd1 liblzma5 libgmp10 libgpg-error0 libcom-err2"

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

die() {
    echo "error: $*" >&2
    exit 1
}

container=no
inside=no
target=''
for arg in "$@"; do
    case "$arg" in
        --container) container=yes ;;
        --inside) inside=yes ;;
        -h | --help)
            sed -n '2,${/^#/!q;s/^# \{0,1\}//;p}' "$0"
            exit 0
            ;;
        -*) die "unknown option: $arg" ;;
        *) target=$arg ;;
    esac
done
[ -n "$target" ] || die "usage: check-appimage.sh [--container] <AppDir or .AppImage>"
[ -e "$target" ] || die "$target does not exist"

# An AppImage is unpacked into a scratch directory first.
scratch=''
cleanup() {
    [ -z "$scratch" ] || rm -rf -- "$scratch"
}
trap cleanup EXIT
if [ -f "$target" ]; then
    target=$(CDPATH='' cd -- "$(dirname -- "$target")" && pwd)/$(basename -- "$target")
    scratch=$(mktemp -d)
    (cd "$scratch" && "$target" --appimage-extract >/dev/null)
    appdir=$scratch/squashfs-root
else
    appdir=$(CDPATH='' cd -- "$target" && pwd)
fi
[ -x "$appdir/AppRun" ] || die "$appdir has no AppRun"

if [ "$container" = yes ]; then
    runtime=${CONTAINER_RUNTIME:-}
    if [ -z "$runtime" ]; then
        for candidate in docker podman; do
            if command -v "$candidate" >/dev/null 2>&1; then
                runtime=$candidate
                break
            fi
        done
    fi
    [ -n "$runtime" ] || die "neither docker nor podman is installed"
    echo "==> ldd in a bare ubuntu:24.04 ($runtime)"
    # The script between the quotes runs in the container's shell.
    # shellcheck disable=SC2016
    "$runtime" run --rm \
        -v "$appdir:/appdir:ro" -v "$script_dir/check-appimage.sh:/check-appimage.sh:ro" \
        -e "HOST_PACKAGES=$HOST_PACKAGES" ubuntu:24.04 sh -c '
            set -eu
            export DEBIAN_FRONTEND=noninteractive
            apt-get update -qq >/dev/null
            # shellcheck disable=SC2086
            apt-get install -y -qq --no-install-recommends $HOST_PACKAGES >/dev/null
            sh /check-appimage.sh --inside /appdir
        '
    exit 0
fi

# Every ELF file in the AppDir.
failed=0
count=0
for file in "$appdir"/usr/bin/* "$appdir"/usr/lib/*; do
    [ -f "$file" ] || continue
    [ "$(head -c 4 "$file" | od -An -c | tr -d ' ')" = '177ELF' ] || continue
    count=$((count + 1))
    problems=$(ldd "$file" 2>&1 | grep 'not found' | sed 's/^[[:space:]]*//' | sort -u) || true
    if [ -n "$problems" ]; then
        failed=$((failed + 1))
        echo "${file#"$appdir"/}:"
        echo "$problems" | sed 's/^/    /'
    fi
done
[ "$count" -gt 0 ] || die "no programs or libraries found in $appdir"
[ "$failed" -eq 0 ] || die "$failed of $count files miss a library"
echo "ldd: $count programs and libraries, nothing missing"

# Nothing may refer to the build machine's library directories by rpath.
for file in "$appdir"/usr/bin/* "$appdir"/usr/lib/*.so*; do
    [ -f "$file" ] || continue
    if command -v patchelf >/dev/null 2>&1; then
        # shellcheck disable=SC2016
        case "$(patchelf --print-rpath "$file" 2>/dev/null)" in
            '$ORIGIN' | '$ORIGIN/../lib') ;;
            *) die "${file#"$appdir"/} has an unexpected rpath" ;;
        esac
    fi
done

if [ "$inside" = yes ]; then
    # The programs start: the loader accepts them and they parse arguments.
    # None of these connects to a session bus or opens a display.
    "$appdir/AppRun" --version
    "$appdir/AppRun" cli --version
    "$appdir/AppRun" daemon --version
    "$appdir/AppRun" gui --help >/dev/null
    echo "start: tether, tetherd and tether-cli ran"
fi
