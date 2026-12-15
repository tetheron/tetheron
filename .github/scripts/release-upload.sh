#!/bin/sh
# Attach files to the draft release of a tag, creating the draft when it
# does not exist yet.
#
# Usage: release-upload.sh <tag> <file>...
# Needs: gh, with GH_TOKEN (contents: write) and GH_REPO set.
#
# The Desktop and the Android workflow both call this. Their publish jobs
# share one concurrency group, so two of them never run at the same time and
# cannot create two drafts for one tag.
#
# A release that is already published is left alone: its files must not
# change under the people who downloaded them.
set -eu

[ $# -ge 2 ] || {
    echo "usage: release-upload.sh <tag> <file>..." >&2
    exit 2
}
tag=$1
shift

if ! gh release view "$tag" >/dev/null 2>&1; then
    echo "==> create the draft release $tag"
    gh release create "$tag" --draft --verify-tag --generate-notes --title "$tag"
fi
if [ "$(gh release view "$tag" --json isDraft --jq .isDraft)" != true ]; then
    echo "error: the release $tag is published; not changing its files" >&2
    exit 1
fi

echo "==> upload to $tag: $*"
gh release upload "$tag" "$@" --clobber
