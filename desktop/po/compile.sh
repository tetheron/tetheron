#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Compile the translations for packaging or for a test.
#
# Usage: desktop/po/compile.sh [--out DIR] [language...]
#
# Without a language: the languages listed in po/LINGUAS, which are the ones
# a package ships. The build scripts in desktop/packaging run it this way.
# With languages (ru, it, ...): those in addition, complete or not, to try a
# translation in progress:
#
#   desktop/po/compile.sh ru && LANGUAGE=ru cargo run -p tether-gtk
#
# Output, under DIR (default: desktop/target/share), laid out like an
# installed system:
#
#   locale/<language>/LC_MESSAGES/tether.mo
#   applications/org.tether.Tether.desktop      with the translations merged in
#   metainfo/org.tether.Tether.metainfo.xml     likewise
#
# The programs in target/debug and target/release read ../share/locale, so
# they find the result without any setting. The directory locale/ is emptied
# first: what is there afterwards is exactly what was asked for.
#
# Needs gettext (msgfmt) and, for the metainfo, the appstream package's
# rules, but only when there is a language to compile.
set -eu

po_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
workspace_dir=$(CDPATH='' cd -- "$po_dir/.." && pwd)
data="$workspace_dir/crates/tether-gtk/data"

out="$workspace_dir/target/share"
extra=
while [ $# -gt 0 ]; do
    case "$1" in
        --out)
            [ $# -ge 2 ] || {
                echo "compile.sh: --out needs a directory" >&2
                exit 2
            }
            out=$2
            shift
            ;;
        -h | --help)
            sed -n '3,${/^#/!q;s/^# \{0,1\}//;p}' "$0"
            exit 0
            ;;
        -*)
            echo "compile.sh: unknown option: $1" >&2
            exit 2
            ;;
        *) extra="$extra $1" ;;
    esac
    shift
done

# LINGUAS: one code per line, "#" starts a comment.
languages=$(sed 's/#.*//' "$po_dir/LINGUAS" | tr -s ' \t\n' '\n' | sed '/^$/d')
for language in $extra; do
    languages=$(printf '%s\n%s\n' "$languages" "$language")
done
languages=$(printf '%s\n' "$languages" | sed '/^$/d' | sort -u)

mkdir -p "$out/applications" "$out/metainfo"
rm -rf -- "$out/locale"
mkdir -p "$out/locale"

if [ -z "$languages" ]; then
    cp -- "$data/org.tether.Tether.desktop" "$out/applications/org.tether.Tether.desktop"
    cp -- "$data/org.tether.Tether.metainfo.xml" "$out/metainfo/org.tether.Tether.metainfo.xml"
    echo "compile.sh: no languages in po/LINGUAS; copied the desktop entry and the metainfo to $out"
    exit 0
fi

command -v msgfmt >/dev/null 2>&1 || {
    echo "compile.sh: msgfmt is not installed (package: gettext)" >&2
    exit 1
}

# msgfmt --desktop and --xml read a directory with a LINGUAS file and the
# .po files it names.
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
for language in $languages; do
    case "$language" in
        *[!A-Za-z0-9_@.]*)
            echo "compile.sh: not a language code: $language" >&2
            exit 1
            ;;
    esac
    [ -f "$po_dir/$language.po" ] || {
        echo "compile.sh: po/$language.po does not exist" >&2
        exit 1
    }
    cp -- "$po_dir/$language.po" "$tmp/$language.po"
    echo "$language" >>"$tmp/LINGUAS"
    mkdir -p "$out/locale/$language/LC_MESSAGES"
    msgfmt --check -o "$out/locale/$language/LC_MESSAGES/tether.mo" "$po_dir/$language.po"
done

msgfmt --desktop --template="$data/org.tether.Tether.desktop" -d "$tmp" \
    -o "$out/applications/org.tether.Tether.desktop"
msgfmt --xml --template="$data/org.tether.Tether.metainfo.xml" -d "$tmp" \
    -o "$out/metainfo/org.tether.Tether.metainfo.xml"
echo "compile.sh: $(echo "$languages" | tr '\n' ' ')-> $out"
