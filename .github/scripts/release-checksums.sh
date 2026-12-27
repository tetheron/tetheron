#!/bin/sh
# Write SHA256SUMS over every file attached to the draft release of a tag
# and attach it, replacing an older one.
#
# Usage: release-checksums.sh <tag>
# Needs: gh, with GH_TOKEN (contents: write) and GH_REPO set.
#
# Runs after the Desktop workflow and again after the Android workflow
# (.github/workflows/release-checksums.yml), in whichever order they finish.
# Each run lists what is attached at that moment, so the file is complete
# after the later of the two. The exit status is 0 when files are still
# missing; the list of what is missing is printed as a notice.
#
# A release that is already published is left alone.
set -eu

[ $# -eq 1 ] || {
    echo "usage: release-checksums.sh <tag>" >&2
    exit 2
}
tag=$1

if ! gh release view "$tag" >/dev/null 2>&1; then
    echo "::notice::no release for $tag yet; nothing to do"
    exit 0
fi
if [ "$(gh release view "$tag" --json isDraft --jq .isDraft)" != true ]; then
    echo "::notice::the release $tag is published; SHA256SUMS is not changed"
    exit 0
fi

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/assets"

count=$(gh release view "$tag" --json assets --jq '[.assets[] | select(.name != "SHA256SUMS")] | length')
if [ "$count" -eq 0 ]; then
    echo "::notice::the release $tag has no files yet; nothing to do"
    exit 0
fi
gh release download "$tag" --dir "$work/assets"
rm -f -- "$work/assets/SHA256SUMS"

(
    cd "$work/assets"
    LC_ALL=C
    export LC_ALL
    # shellcheck disable=SC2035
    sha256sum -- * >"$work/SHA256SUMS"
)
echo "==> SHA256SUMS of $tag"
cat "$work/SHA256SUMS"

gh release upload "$tag" "$work/SHA256SUMS" --clobber

# What a complete release has: the four desktop files for each architecture
# and the APK. Say what is not there yet.
missing=''
for pattern in 'tether_*_amd64.deb' 'tether_*_arm64.deb' \
    'tether-*-linux-x86_64.tar.gz' 'tether-*-linux-aarch64.tar.gz' \
    'Tetheron-*-x86_64.AppImage' 'Tetheron-*-x86_64.AppImage.zsync' \
    'Tetheron-*-aarch64.AppImage' 'Tetheron-*-aarch64.AppImage.zsync' \
    'tether-android-*.apk'; do
    # shellcheck disable=SC2086
    set -- "$work/assets"/$pattern
    [ -e "$1" ] || missing="$missing $pattern"
done
if [ -n "$missing" ]; then
    echo "::notice::SHA256SUMS of $tag does not cover yet:$missing"
else
    echo "::notice::SHA256SUMS of $tag covers all nine release files"
fi
