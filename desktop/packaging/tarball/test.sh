#!/bin/sh
# Test the tarball's install script without root and without touching the
# system: install into a scratch directory with DESTDIR, look at the result,
# uninstall, and expect nothing left.
#
# Usage: desktop/packaging/tarball/test.sh [tarball]
# Default: the newest desktop/target/tarball/tether-*.tar.gz
# (build one with desktop/packaging/build-tarball.sh).
set -eu

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
workspace_dir=$(CDPATH='' cd -- "$script_dir/../.." && pwd)

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

tarball=${1:-}
if [ -z "$tarball" ]; then
    # shellcheck disable=SC2012
    tarball=$(ls -t "$workspace_dir"/target/tarball/tether-*.tar.gz 2>/dev/null | head -n 1)
fi
if [ -z "$tarball" ] || [ ! -f "$tarball" ]; then
    fail "no tarball; run desktop/packaging/build-tarball.sh first"
fi

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
tar -xzf "$tarball" -C "$tmp"
cd "$tmp"/tether-*/

./install.sh --help >/dev/null || fail "--help"

# Check the suggested command without depending on the build host's packages.
# Point a copy at a fixture and make one optional component absent.
sed 's|/etc/os-release|./os-release|g; s/^avahi-daemon /tether-test-missing /' install.sh >"$tmp/check.sh"
for release in 'ID=opensuse-tumbleweed' 'ID_LIKE="opensuse suse"' 'ID_LIKE=suse'; do
    echo "$release" >"$tmp/os-release"
    (cd "$tmp" && sh ./check.sh --check) >"$tmp/hints"
    grep -q '^  sudo zypper install .*gstreamer-plugins-bad' "$tmp/hints" ||
        fail "no openSUSE package hints for $release"
done

# Model the two builds of libopenh264-8 without depending on host codecs.
sed -n '/^have_h264_decoder() {/,/^}/p' install.sh >"$tmp/decoder.sh"
# The sourced decoder calls the three stubs below indirectly.
# shellcheck disable=SC2317
(
    # shellcheck disable=SC1091
    . "$tmp/decoder.sh"
    distro_family() { echo suse; }
    have_gst_plugin() { [ "$1" = openh264 ]; }
    rpm() { echo "$version"; }
    version=2.6.0~noopenh264
    if have_h264_decoder; then fail "accepted the placeholder decoder"; fi
    version=2.6.0
    have_h264_decoder || fail "rejected OpenH264"
)

# Default prefix.
DESTDIR="$tmp/root" ./install.sh --skip-checks >/dev/null || fail "install with DESTDIR"
for program in tetherd tether tether-cli tether-uninstall; do
    [ -x "$tmp/root/usr/local/bin/$program" ] || fail "$program is not installed as a program"
done
grep -q '^ExecStart=/usr/local/bin/tetherd$' "$tmp/root/usr/local/lib/systemd/user/tetherd.service" ||
    fail "the unit does not start /usr/local/bin/tetherd"
grep -q '^Exec=/usr/local/bin/tetherd$' "$tmp/root/usr/local/share/dbus-1/services/org.tether.Daemon.service" ||
    fail "the D-Bus file does not start /usr/local/bin/tetherd"
[ -x "$tmp/root/usr/libexec/tether/tether-webcam-setup" ] || fail "the webcam helper is not at its fixed place"
[ -f "$tmp/root/usr/share/polkit-1/actions/org.tether.webcam-setup.policy" ] || fail "the polkit action is missing"

# Every file the script lists is there.
# shellcheck disable=SC2016
sed -n '/^payload() {/,/^}/p' install.sh | awk '/^[0-9][0-9][0-9] /{print $3}' |
    sed 's|\$prefix|/usr/local|' | while read -r path; do
    [ -e "$tmp/root$path" ] || fail "$path was not installed"
done

# The translations the tarball has are installed under the prefix.
for catalogue in share/locale/*/LC_MESSAGES/tether.mo; do
    [ -f "$catalogue" ] || continue
    [ -f "$tmp/root/usr/local/$catalogue" ] || fail "$catalogue was not installed"
done

# A custom prefix reaches the unit and the D-Bus file.
DESTDIR="$tmp/r2" ./install.sh --skip-checks --prefix /opt/tether >/dev/null || fail "install with --prefix"
grep -q '^ExecStart=/opt/tether/bin/tetherd$' "$tmp/r2/opt/tether/lib/systemd/user/tetherd.service" ||
    fail "the unit ignores --prefix"
grep -q '^Exec=/opt/tether/bin/tetherd$' "$tmp/r2/opt/tether/share/dbus-1/services/org.tether.Daemon.service" ||
    fail "the D-Bus file ignores --prefix"

# The installed copy removes everything again.
DESTDIR="$tmp/root" "$tmp/root/usr/local/bin/tether-uninstall" >/dev/null || fail "tether-uninstall"
left=$(find "$tmp/root" -type f)
[ -z "$left" ] || fail "uninstall left files behind: $left"
DESTDIR="$tmp/r2" ./install.sh --uninstall --prefix /opt/tether >/dev/null || fail "--uninstall with --prefix"
left=$(find "$tmp/r2" -type f)
[ -z "$left" ] || fail "uninstall left files behind: $left"

# The tarball for another processor is refused. The daemon of a copy of the
# tarball becomes an ELF header, as far as install.sh reads one, with the
# machine this computer is not.
cp -R . "$tmp/other"
{
    printf '\177ELF\002\001\001\000\000\000\000\000\000\000\000\000\003\000'
    case "$(uname -m)" in
        aarch64) printf '\076\000' ;; # x86_64
        *) printf '\267\000' ;;       # aarch64
    esac
} >"$tmp/other/bin/tetherd"
if (cd "$tmp/other" && ./install.sh --check >"$tmp/check.out" 2>&1); then
    fail "--check accepts programs for another processor"
fi
grep -q '^wrong tarball: ' "$tmp/check.out" || fail "--check does not say that the tarball is the wrong one"
if (cd "$tmp/other" && DESTDIR="$tmp/r3" ./install.sh >/dev/null 2>&1); then
    fail "install.sh installs programs for another processor"
fi
[ ! -e "$tmp/r3/usr/local/bin/tetherd" ] || fail "programs for another processor were installed"
# Somebody who stages them for another machine can still do so.
(cd "$tmp/other" && DESTDIR="$tmp/r3" ./install.sh --skip-checks >/dev/null) ||
    fail "--skip-checks does not install programs for another processor"
[ -x "$tmp/r3/usr/local/bin/tetherd" ] || fail "--skip-checks did not install the programs"

echo "install.sh: ok ($(basename -- "$tarball"))"
