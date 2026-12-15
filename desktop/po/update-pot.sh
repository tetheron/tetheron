#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Write the translation template desktop/po/tether.pot from the source: the
# text of the desktop app, of the daemon and of the package hints both show
# (extract.py), and the desktop entry and the AppStream metainfo (xgettext).
#
# Usage: desktop/po/update-pot.sh           write tether.pot
#        desktop/po/update-pot.sh --check   fail when tether.pot is out of date
#
# Needs python3, gettext (xgettext, msgcat, msgfmt) and the metainfo rules of
# the appstream package (/usr/share/gettext/its/metainfo.its).
#
# The result has no dates and no line numbers, so it changes only when the
# text does. Run it after changing any text and commit tether.pot.
set -eu

po_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
workspace_dir=$(CDPATH='' cd -- "$po_dir/.." && pwd)

mode=update
case "${1:-}" in
    '') ;;
    --check) mode=check ;;
    *)
        echo "usage: $0 [--check]" >&2
        exit 2
        ;;
esac

for tool in python3 xgettext msgcat msgfmt; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "update-pot.sh: $tool is not installed (packages: python3, gettext)" >&2
        exit 1
    }
done

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

# Paths in the template are relative to desktop/.
cd "$workspace_dir"
data=crates/tether-gtk/data

python3 po/extract.py . crates/tether-distro/src crates/tether-gtk/src crates/tetherd/src >"$tmp/rust.pot"

# The data files, in the way msgfmt --desktop and msgfmt --xml look the text
# up again when compile.sh merges the translations into them.
xgettext --from-code=UTF-8 --omit-header --no-wrap --add-location=file \
    --add-comments=Translators: \
    -o "$tmp/data.pot" \
    "$data/org.tether.Tether.desktop" "$data/org.tether.Tether.metainfo.xml"
[ -s "$tmp/data.pot" ] || {
    echo "update-pot.sh: xgettext found no text in the desktop entry and the metainfo" >&2
    echo "(is the appstream package installed? It has the rules for metainfo files.)" >&2
    exit 1
}

LC_ALL=C msgcat --use-first --no-wrap --add-location=file \
    -o "$tmp/tether.pot" "$tmp/rust.pot" "$tmp/data.pot"
msgfmt --check-format -o /dev/null "$tmp/tether.pot"

if [ "$mode" = check ]; then
    if cmp -s "$tmp/tether.pot" po/tether.pot; then
        echo "po/tether.pot is up to date ($(($(grep -c '^msgid ' po/tether.pot) - 1)) entries)"
    else
        echo "po/tether.pot is out of date. Run desktop/po/update-pot.sh and commit the result." >&2
        diff -u po/tether.pot "$tmp/tether.pot" | head -n 60 >&2 || true
        exit 1
    fi
else
    cp -- "$tmp/tether.pot" po/tether.pot
    echo "po/tether.pot: $(($(grep -c '^msgid ' po/tether.pot) - 1)) entries"
fi
