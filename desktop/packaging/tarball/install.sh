#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Install Tetheron from the release tarball on a distribution that has no
# Debian package (Fedora, Arch, openSUSE and their relatives).
#
#   sudo ./install.sh               install or update, under /usr/local
#   sudo ./install.sh --uninstall   remove what this script installed
#   ./install.sh --check            only check the dependencies
#
# The script copies itself to <prefix>/bin/tether-uninstall. Run under that
# name it removes the installation it belongs to.
#
# Options:
#   --prefix DIR    install under DIR instead of /usr/local
#   --skip-checks   install even when the programs would not start here
#   -h, --help      print this text
#
# DESTDIR=<dir> stages the files under <dir> and leaves the running system
# alone (no service enablement, no cache refresh). It needs no root rights.
#
# Three files have fixed places, whatever the prefix: the daemon looks for
# the webcam set-up helper in /usr/libexec/tether, polkit reads actions only
# from /usr/share/polkit-1/actions, and ufw reads application profiles only
# from /etc/ufw/applications.d.
#
# The script never installs distribution packages. It prints the command for
# the ones that are missing.

set -eu

# --- Distribution packages ----------------------------------------------------
# docs/how-to/install-desktop.md and README.md show the same lists, and
# crates/tether-distro has the names the programs show in their hints.
# Change them together.

FEDORA_REQUIRED="gtk4 libadwaita avahi android-tools pipewire pipewire-utils wireplumber bluez gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugins-bad-free gstreamer1-plugin-openh264"
ARCH_REQUIRED="gtk4 libadwaita avahi android-tools pipewire pipewire-audio wireplumber bluez gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav"
SUSE_REQUIRED="libgtk-4-1 libadwaita-1-0 avahi android-tools pipewire pipewire-tools pipewire-spa-plugins-0_2 wireplumber bluez gstreamer-plugins-base gstreamer-plugins-good gstreamer-plugins-bad libopenh264-8"

# --- Arguments ----------------------------------------------------------------

usage() {
    # The comment block at the top of this file.
    sed -n '3,${/^#/!q;s/^# \{0,1\}//;p}' "$0"
}

die() {
    echo "error: $*" >&2
    exit 1
}

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

mode=install
prefix=/usr/local
skip_checks=no
destdir=${DESTDIR:-}

# Installed as <prefix>/bin/tether-uninstall, the script removes that prefix.
case "$(basename -- "$0")" in
    tether-uninstall)
        mode=uninstall
        prefix=$(dirname -- "$script_dir")
        prefix=${prefix#"$destdir"}
        ;;
esac

while [ $# -gt 0 ]; do
    case "$1" in
        --uninstall) mode=uninstall ;;
        --check) mode=check ;;
        --skip-checks) skip_checks=yes ;;
        --prefix)
            [ $# -ge 2 ] || die "--prefix needs a directory"
            prefix=$2
            shift
            ;;
        --prefix=*) prefix=${1#--prefix=} ;;
        -h | --help)
            usage
            exit 0
            ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
    shift
done

prefix=${prefix%/}

case "$prefix" in
    /*) ;;
    *) die "the prefix must be an absolute path: $prefix" ;;
esac
case "$prefix$destdir" in
    *[[:space:]]*) die "the prefix and DESTDIR must not contain white space" ;;
esac

# --- What is installed where --------------------------------------------------
# One line per file: mode, path in the tarball, path on the system.

payload() {
    cat <<EOF
755 bin/tetherd $prefix/bin/tetherd
755 bin/tether $prefix/bin/tether
755 bin/tether-cli $prefix/bin/tether-cli
755 install.sh $prefix/bin/tether-uninstall
644 lib/systemd/user/tetherd.service $prefix/lib/systemd/user/tetherd.service
644 share/dbus-1/services/org.tether.Daemon.service $prefix/share/dbus-1/services/org.tether.Daemon.service
644 share/applications/org.tether.Tether.desktop $prefix/share/applications/org.tether.Tether.desktop
644 share/icons/hicolor/scalable/apps/org.tether.Tether.svg $prefix/share/icons/hicolor/scalable/apps/org.tether.Tether.svg
644 share/metainfo/org.tether.Tether.metainfo.xml $prefix/share/metainfo/org.tether.Tether.metainfo.xml
644 share/doc/tether/wireplumber/51-tether.lua $prefix/share/doc/tether/wireplumber/51-tether.lua
644 share/doc/tether/wireplumber/51-tether.conf $prefix/share/doc/tether/wireplumber/51-tether.conf
644 share/doc/tether/wireplumber/README.md $prefix/share/doc/tether/wireplumber/README.md
644 share/doc/tether/LICENSE $prefix/share/doc/tether/LICENSE
644 share/doc/tether/NOTICE $prefix/share/doc/tether/NOTICE
755 libexec/tether/tether-webcam-setup /usr/libexec/tether/tether-webcam-setup
644 share/polkit-1/actions/org.tether.webcam-setup.policy /usr/share/polkit-1/actions/org.tether.webcam-setup.policy
644 ufw/tether /etc/ufw/applications.d/tether
EOF
    # The translations: the languages this tarball has.
    for catalogue in "$script_dir"/share/locale/*/LC_MESSAGES/tether.mo; do
        [ -f "$catalogue" ] || continue
        echo "644 ${catalogue#"$script_dir"/} $prefix/${catalogue#"$script_dir"/}"
    done
}

# Directories that hold nothing but Tetheron's files; removed when empty.
own_dirs() {
    cat <<EOF
$prefix/share/doc/tether/wireplumber
$prefix/share/doc/tether
/usr/libexec/tether
EOF
}

# --- Dependency check ---------------------------------------------------------

# "fedora", "arch", "suse", "debian" or "other", from /etc/os-release.
distro_family() {
    ids=$(
        ID=''
        ID_LIKE=''
        # shellcheck disable=SC1091
        [ -r /etc/os-release ] && . /etc/os-release
        echo "$ID $ID_LIKE"
    )
    for id in $ids; do
        case "$id" in
            fedora | rhel | centos) echo fedora && return ;;
            arch | archlinux | manjaro | endeavouros | cachyos) echo arch && return ;;
            opensuse | opensuse-tumbleweed | opensuse-leap | suse) echo suse && return ;;
            debian | ubuntu | linuxmint) echo debian && return ;;
        esac
    done
    echo other
}

print_install_command() {
    case "$(distro_family)" in
        fedora)
            echo "  sudo dnf install $FEDORA_REQUIRED"
            ;;
        arch)
            echo "  sudo pacman -S --needed $ARCH_REQUIRED"
            ;;
        suse)
            echo "  sudo zypper install $SUSE_REQUIRED"
            echo "  On Tumbleweed, use libopenh264-8 from the openSUSE OpenH264 repository."
            ;;
        debian)
            echo "  This system uses Debian packages. Install the .deb from the releases"
            echo "  page in place of this tarball; apt then installs what is needed."
            ;;
        *)
            echo "  Install your distribution's packages for: GTK 4.14, libadwaita 1.5,"
            echo "  Avahi, adb, PipeWire with its tools and Bluetooth plug-in, WirePlumber,"
            echo "  BlueZ, the GStreamer base, good and bad plug-ins and an H.264 decoder."
            ;;
    esac
    echo "  Details: https://tetheron.github.io/tetheron/how-to/install-desktop.html"
}

have_command() {
    command -v "$1" >/dev/null 2>&1 || [ -x "/usr/sbin/$1" ] || [ -x "/sbin/$1" ]
}

have_gst_plugin() {
    for dir in /usr/lib64/gstreamer-1.0 /usr/lib/gstreamer-1.0 /usr/lib/*-linux-gnu/gstreamer-1.0; do
        [ -e "$dir/libgst$1.so" ] && return 0
    done
    return 1
}

have_h264_decoder() {
    have_gst_plugin libav && return 0
    have_gst_plugin openh264 || return 1
    # Tumbleweed's noopenh264 provides the same library and plug-in files
    # as the decoder but cannot decode video.
    if [ "$(distro_family)" = suse ] && command -v rpm >/dev/null 2>&1; then
        case "$(rpm -q --qf '%{VERSION}' libopenh264-8 2>/dev/null)" in
            *noopenh264*) return 1 ;;
        esac
    fi
    return 0
}

# The processor a program is built for, as `uname -m` names it, from the
# machine field of its ELF header. Prints nothing for a file that is for
# neither of the two processors the tarball is published for.
program_machine() {
    case "$(od -An -tu1 -j18 -N2 "$1" 2>/dev/null | awk '{print $1, $2}')" in
        '62 0') echo x86_64 ;;
        '183 0') echo aarch64 ;;
    esac
}

# Sets missing_required and missing_optional (counts) and wrong_machine, and
# prints what it finds.
check_dependencies() {
    missing_required=0
    missing_optional=0
    wrong_machine=no

    # A tarball for another processor. Its programs cannot run here, and
    # the checks below have nothing to say about them.
    machine=$(uname -m)
    built_for=$(program_machine "$script_dir/bin/tetherd")
    if [ -n "$built_for" ] && [ "$built_for" != "$machine" ]; then
        missing_required=1
        wrong_machine=yes
        echo "wrong tarball: its programs are built for $built_for, and this computer is $machine."
        case "$machine" in
            x86_64 | aarch64)
                echo "  Download the tarball whose name ends in -linux-$machine.tar.gz:"
                echo "  https://github.com/tetheron/tetheron/releases"
                ;;
            *)
                echo "  There is no tarball for $machine. Build Tetheron from source:"
                echo "  https://tetheron.github.io/tetheron/contributing/build-and-run.html"
                ;;
        esac
        return 0
    fi

    # Shared libraries the programs link to, and symbols a library that is
    # too old does not have (glibc older than the build's, GTK before 4.14,
    # libadwaita before 1.5). "not a dynamic executable" is what ldd says
    # about a program this system has no loader for.
    if command -v ldd >/dev/null 2>&1; then
        for program in tetherd tether tether-cli; do
            [ -f "$script_dir/bin/$program" ] || continue
            problems=$(ldd -r "$script_dir/bin/$program" 2>&1 |
                grep -E 'not found|undefined symbol|not a dynamic executable' |
                sed 's/^[[:space:]]*//' | sort -u) || true
            if [ -n "$problems" ]; then
                missing_required=$((missing_required + 1))
                echo "missing: $program cannot run on this system:"
                echo "$problems" | sed 's/^/    /' | head -n 12
            fi
        done
    fi

    while read -r command purpose; do
        if ! have_command "$command"; then
            missing_optional=$((missing_optional + 1))
            echo "missing: $command ($purpose)"
        fi
    done <<EOF
avahi-daemon finding the phone on the network
adb installing the phone app, screen mirroring, webcam
pw-dump call audio on this computer
wpctl call audio on this computer
EOF

    while read -r plugin purpose; do
        if ! have_gst_plugin "$plugin"; then
            missing_optional=$((missing_optional + 1))
            echo "missing: GStreamer plug-in $plugin ($purpose)"
        fi
    done <<EOF
opus phone audio on this computer
opengl the phone screen window
video4linux2 phone as webcam
videoparsersbad the phone screen window, webcam
EOF
    if ! have_h264_decoder; then
        missing_optional=$((missing_optional + 1))
        echo "missing: a software H.264 decoder for GStreamer (the phone screen window, webcam)"
    fi

    if [ $((missing_required + missing_optional)) -gt 0 ]; then
        echo
        echo "Install the missing parts:"
        print_install_command
        echo
    fi
}

# --- Install ------------------------------------------------------------------

need_root() {
    [ -n "$destdir" ] && return 0
    [ "$(id -u)" -eq 0 ] || die "run this as root: sudo $0 $*"
}

# Whether $1 or its nearest existing parent can be written to. /usr is
# read-only on image-based systems such as Fedora Silverblue.
can_write() {
    dir=$1
    while [ ! -d "$dir" ]; do
        dir=$(dirname -- "$dir")
    done
    [ -w "$dir" ]
}

do_install() {
    [ -f "$script_dir/bin/tetherd" ] ||
        die "bin/tetherd is not next to this script. Run install.sh from the unpacked tarball."
    need_root

    if [ -z "$destdir" ] && [ "$prefix" != /usr ] && [ -e /usr/bin/tetherd ]; then
        die "/usr/bin/tetherd exists: Tetheron is installed from a package. Remove that package first."
    fi

    check_dependencies
    if [ "$wrong_machine" = yes ] && [ "$skip_checks" = no ]; then
        die "the programs cannot run on this computer. Nothing was installed."
    fi
    if [ "$missing_required" -gt 0 ] && [ "$skip_checks" = no ]; then
        die "the programs would not start. Install the missing libraries and run this again, or pass --skip-checks."
    fi

    skipped_webcam=no
    payload | while read -r file_mode source target; do
        case "$target" in
            /etc/ufw/*)
                # Only where ufw is installed.
                [ -n "$destdir" ] || [ -d /etc/ufw/applications.d ] || continue
                ;;
            /usr/libexec/* | /usr/share/polkit-1/*)
                if [ -z "$destdir" ] && ! can_write "$(dirname -- "$target")"; then
                    echo "skipped: $target (read-only file system)"
                    continue
                fi
                ;;
        esac
        mkdir -p "$destdir$(dirname -- "$target")"
        case "$source" in
            *.service)
                # The unit and the D-Bus activation file name the daemon by
                # its full path.
                sed "s|/usr/bin/tetherd|$prefix/bin/tetherd|g" "$script_dir/$source" >"$destdir$target.new"
                ;;
            *)
                cp -- "$script_dir/$source" "$destdir$target.new"
                ;;
        esac
        chmod "$file_mode" "$destdir$target.new"
        # Rename over the old file, so that a running program keeps its copy.
        mv -f -- "$destdir$target.new" "$destdir$target"
    done
    [ -e "$destdir/usr/libexec/tether/tether-webcam-setup" ] || skipped_webcam=yes

    echo "Installed Tetheron under $destdir$prefix."

    if [ -n "$destdir" ]; then
        return 0
    fi

    # Best effort from here on: none of these may fail the installation.
    if command -v restorecon >/dev/null 2>&1; then
        payload | while read -r _ _ target; do
            [ -e "$target" ] && restorecon "$target" >/dev/null 2>&1
        done || true
    fi
    if command -v systemctl >/dev/null 2>&1; then
        # Start the daemon with every user's session, like the Debian package.
        systemctl --global enable tetherd.service >/dev/null 2>&1 || true
    fi
    if command -v ufw >/dev/null 2>&1; then
        ufw app update Tether >/dev/null 2>&1 || true
    fi
    refresh_caches
    reload_session_bus

    if [ "$skipped_webcam" = yes ]; then
        echo "Phone as webcam cannot create its virtual camera on this system:"
        echo "/usr is read-only, so the set-up helper was not installed."
    fi
    if [ "$bus_blind" = yes ]; then
        echo "Note: your session bus does not read $prefix/share/dbus-1/services, so it"
        echo "cannot start the daemon on demand. The daemon still starts at login. For the"
        echo "rest, add $prefix/share to XDG_DATA_DIRS for your session and log in again."
    fi
    case ":$PATH:" in
        *":$prefix/bin:"*) ;;
        *) echo "Note: $prefix/bin is not in PATH. Add it, or start the programs by their full path." ;;
    esac
    cat <<EOF

Next, as your own user (not root):

  systemctl --user daemon-reload
  systemctl --user enable --now tetherd.service
  tether-cli self

Until you log in again, a session bus run by dbus-broker (Fedora, Arch) may not
know that it can start the daemon on demand. If tether-cli prints "The name is
not activatable", make the bus read its service files again:

  $RELOAD_BUS

If a firewall is active, allow TCP 7360, UDP 7360 and UDP 5353 from your
local network. With firewalld:

  sudo firewall-cmd --permanent --add-port=7360/tcp --add-port=7360/udp --add-service=mdns
  sudo firewall-cmd --reload

To remove Tetheron later: sudo $prefix/bin/tether-uninstall
EOF
}

# dbus-broker reads the D-Bus activation files when it starts and when it is
# asked to, and in between it notices new files only in directories that
# existed when it started. <prefix>/share/dbus-1/services usually did not.
# Without this, the session bus of a user who is logged in answers "The name
# is not activatable" until the next login. Done for the user who ran sudo; others have the command in
# the next steps.
#
# A bus looks for the files in the share directories of XDG_DATA_DIRS, as it
# was when the bus started (/usr/local/share and /usr/share when unset).
# Sets bus_blind=yes when the reloaded bus still cannot start the daemon.
BUS_CALL="busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus"
RELOAD_BUS="$BUS_CALL ReloadConfig"
bus_blind=no

reload_session_bus() {
    user=${SUDO_USER:-}
    [ -n "$user" ] && [ "$user" != root ] || return 0
    command -v busctl >/dev/null 2>&1 && command -v runuser >/dev/null 2>&1 || return 0
    uid=$(id -u "$user" 2>/dev/null) || return 0
    [ -S "/run/user/$uid/bus" ] || return 0
    set -- runuser -u "$user" -- env XDG_RUNTIME_DIR="/run/user/$uid" \
        DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus"
    # shellcheck disable=SC2086
    "$@" $RELOAD_BUS >/dev/null 2>&1 || return 0
    [ "$mode" = install ] || return 0
    # shellcheck disable=SC2086
    names=$("$@" $BUS_CALL ListActivatableNames 2>/dev/null) || return 0
    case "$names" in
        *'"org.tether.Daemon"'*) ;;
        *) bus_blind=yes ;;
    esac
}

refresh_caches() {
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q "$prefix/share/applications" >/dev/null 2>&1 || true
    fi
    for tool in gtk-update-icon-cache gtk4-update-icon-cache; do
        if command -v "$tool" >/dev/null 2>&1 && [ -d "$prefix/share/icons/hicolor" ]; then
            "$tool" -q -t -f "$prefix/share/icons/hicolor" >/dev/null 2>&1 || true
            break
        fi
    done
}

# --- Uninstall ----------------------------------------------------------------

do_uninstall() {
    need_root --uninstall
    [ -e "$destdir$prefix/bin/tetherd" ] || [ -e "$destdir$prefix/bin/tether-uninstall" ] ||
        die "Tetheron is not installed under $destdir$prefix"

    if [ -z "$destdir" ] && command -v systemctl >/dev/null 2>&1; then
        systemctl --global disable tetherd.service >/dev/null 2>&1 || true
    fi

    payload | while read -r _ _ target; do
        rm -f -- "$destdir$target"
    done
    # The translations of whatever version was installed. The directories
    # stay: other programs' translations live in them.
    for catalogue in "$destdir$prefix"/share/locale/*/LC_MESSAGES/tether.mo; do
        [ -f "$catalogue" ] || continue
        rm -f -- "$catalogue"
    done
    own_dirs | while read -r dir; do
        rmdir -- "$destdir$dir" 2>/dev/null || true
    done
    if [ -z "$destdir" ]; then
        refresh_caches
        reload_session_bus
    fi

    echo "Removed Tetheron from $destdir$prefix."
    if [ -z "$destdir" ]; then
        cat <<EOF

A daemon that is still running stops at logout, or now with:

  systemctl --user stop tetherd.service

Settings, pairings and caches stay in ~/.config/tether, ~/.local/share/tether
and ~/.cache/tether.
EOF
    fi
}

# --- Main ---------------------------------------------------------------------

case "$mode" in
    check)
        check_dependencies
        if [ "$missing_required" -gt 0 ]; then
            exit 1
        fi
        if [ "$missing_optional" -eq 0 ]; then
            echo "Everything Tetheron needs is installed."
        fi
        ;;
    install) do_install ;;
    uninstall) do_uninstall ;;
esac
