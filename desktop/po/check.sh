#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Check the translations in desktop/po against the policy in
# docs/contributing/translating.md:
#
#   - every .po file, listed in LINGUAS or not, is valid and keeps the
#     placeholders of the English text (msgfmt --check-format, after the
#     file was brought up to the current template);
#   - every language in LINGUAS has a .po file with a correct header and
#     with no untranslated and no fuzzy entry for the current template;
#   - the Debian package installs exactly the languages in LINGUAS.
#
# Usage: desktop/po/check.sh               check desktop/po
#        desktop/po/check.sh --self-test   show that the check fails when it
#                                          should, on files in a temporary
#                                          directory
#
# Needs gettext (msgfmt, msgmerge, msgattrib). No network.
set -eu

po_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
workspace_dir=$(CDPATH='' cd -- "$po_dir/.." && pwd)

for tool in msgfmt msgmerge msgattrib; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "check.sh: $tool is not installed (package: gettext)" >&2
        exit 1
    }
done

# linguas <dir>: the codes in <dir>/LINGUAS, one per line, in file order.
linguas() {
    sed 's/#.*//' "$1/LINGUAS" | tr -s ' \t\n' '\n' | sed '/^$/d'
}

# check_dir <dir with tether.pot, LINGUAS and *.po> [<Cargo.toml of the package>]
# Prints what is wrong; returns 1 when something is.
check_dir() {
    dir=$1
    manifest=${2:-}
    bad=0
    work=$(mktemp -d)

    [ -f "$dir/tether.pot" ] || {
        echo "error: $dir/tether.pot is missing"
        rm -rf -- "$work"
        return 1
    }
    [ -f "$dir/LINGUAS" ] || {
        echo "error: $dir/LINGUAS is missing"
        rm -rf -- "$work"
        return 1
    }
    listed=$(linguas "$dir")

    for po in "$dir"/*.po; do
        [ -f "$po" ] || continue
        language=$(basename -- "$po" .po)
        # Entries marked fuzzy are drafts that no program uses: leave them
        # out. Then bring the file up to the current template, so that a file
        # made from an older template is checked against today's text and a
        # format flag that was deleted comes back.
        if ! msgattrib --no-fuzzy --no-obsolete --no-wrap -o "$work/clean.po" "$po" 2>"$work/log" ||
            ! msgmerge --quiet --no-fuzzy-matching --no-wrap -o "$work/$language.po" \
                "$work/clean.po" "$dir/tether.pot" 2>>"$work/log"; then
            echo "error: $language.po cannot be read:"
            sed 's/^/    /' "$work/log"
            bad=1
            continue
        fi
        # msgmerge marks a translation fuzzy when it does not fit the format
        # of the English text, and msgfmt does not look at fuzzy entries.
        msgattrib --only-fuzzy --no-wrap -o "$work/misfit.po" "$work/$language.po" 2>/dev/null || true
        if [ -s "$work/misfit.po" ] && grep -q '^msgid "..*"' "$work/misfit.po"; then
            echo "error: $language.po has translations whose placeholders differ from the English text:"
            grep '^msgid "..*"' "$work/misfit.po" | sed 's/^/    /'
            bad=1
            continue
        fi
        if ! LC_ALL=C msgfmt --check-format --statistics -o /dev/null \
            "$work/$language.po" 2>"$work/log"; then
            echo "error: $language.po has a translation whose placeholders differ from the English text:"
            sed 's/^/    /' "$work/log"
            bad=1
            continue
        fi
        statistics=$(tail -n 1 "$work/log")
        if echo "$listed" | grep -qxF "$language"; then
            if ! LC_ALL=C msgfmt --check -o /dev/null "$po" 2>"$work/log"; then
                echo "error: $language.po is listed in LINGUAS and msgfmt --check refuses it:"
                sed 's/^/    /' "$work/log"
                bad=1
            fi
            case "$statistics" in
                *untranslated*)
                    echo "error: $language is listed in LINGUAS but not complete (fuzzy entries count as untranslated): $statistics"
                    bad=1
                    ;;
                *) echo "ok: $language (offered): $statistics" ;;
            esac
        else
            echo "ok: $language (in progress, not offered): $statistics"
        fi
    done

    for language in $listed; do
        [ -f "$dir/$language.po" ] || {
            echo "error: $language is listed in LINGUAS but $language.po does not exist"
            bad=1
        }
    done

    if [ -n "$manifest" ]; then
        packaged=$(sed -n 's|^ *\["target/release/\.\./share/locale/\([^/]*\)/LC_MESSAGES/tether\.mo", "usr/share/locale/\([^/]*\)/LC_MESSAGES/", "644"\],$|\1 \2|p' "$manifest" |
            while read -r from to; do
                [ "$from" = "$to" ] && echo "$from" || echo "$from!=$to"
            done)
        if [ "$packaged" != "$listed" ]; then
            echo "error: the languages in LINGUAS and the locale lines of [package.metadata.deb] in"
            echo "    $manifest differ:"
            echo "    LINGUAS:    $(echo "$listed" | tr '\n' ' ')"
            echo "    Cargo.toml: $(echo "$packaged" | tr '\n' ' ')"
            bad=1
        fi
    fi

    rm -rf -- "$work"
    return "$bad"
}

# --- Self-test ----------------------------------------------------------------

self_test() {
    tmp=$(mktemp -d)
    trap 'rm -rf -- "$tmp"' EXIT
    failures=0

    # expect <pass|fail> <name> <dir> [<manifest>]
    expect() {
        want=$1
        name=$2
        shift 2
        if check_dir "$@" >"$tmp/out" 2>&1; then got=pass; else got=fail; fi
        if [ "$got" = "$want" ]; then
            echo "self-test ok: $name ($got)"
            grep '^error:' "$tmp/out" | sed 's/^/    /' || true
        else
            echo "self-test FAILED: $name: expected $want, got $got"
            sed 's/^/    /' "$tmp/out"
            failures=$((failures + 1))
        fi
    }

    # fixture <dir>: a template with a plain, a placeholder and a plural
    # entry, an empty LINGUAS and a complete translation xx.po.
    fixture() {
        mkdir -p "$1"
        cat >"$1/tether.pot" <<'POT'
msgid ""
msgstr ""
"Project-Id-Version: tetheron\n"
"Content-Type: text/plain; charset=UTF-8\n"
"Content-Transfer-Encoding: 8bit\n"

msgid "Pair"
msgstr ""

#, python-brace-format
msgid "Sent {n} of {total} to {device}"
msgstr ""

#, python-brace-format
msgid "{n} photo"
msgid_plural "{n} photos"
msgstr[0] ""
msgstr[1] ""
POT
        : >"$1/LINGUAS"
        cat >"$1/xx.po" <<'PO'
msgid ""
msgstr ""
"Project-Id-Version: tetheron\n"
"PO-Revision-Date: 2026-12-14 12:00+0000\n"
"Last-Translator: Nobody <nobody@example.org>\n"
"Language-Team: none\n"
"Language: xx\n"
"MIME-Version: 1.0\n"
"Content-Type: text/plain; charset=UTF-8\n"
"Content-Transfer-Encoding: 8bit\n"
"Plural-Forms: nplurals=2; plural=(n != 1);\n"

msgid "Pair"
msgstr "[Pair]"

#, python-brace-format
msgid "Sent {n} of {total} to {device}"
msgstr "[{device}: {n} / {total}]"

#, python-brace-format
msgid "{n} photo"
msgid_plural "{n} photos"
msgstr[0] "[{n} photo]"
msgstr[1] "[{n} photos]"
PO
    }
    manifest_with() {
        : >"$tmp/Cargo.toml"
        for language in "$@"; do
            echo "    [\"target/release/../share/locale/$language/LC_MESSAGES/tether.mo\", \"usr/share/locale/$language/LC_MESSAGES/\", \"644\"]," >>"$tmp/Cargo.toml"
        done
    }

    fixture "$tmp/a"
    expect pass "no language offered, one complete file" "$tmp/a"

    fixture "$tmp/b"
    echo xx >"$tmp/b/LINGUAS"
    manifest_with xx
    expect pass "complete language offered and packaged" "$tmp/b" "$tmp/Cargo.toml"

    manifest_with
    expect fail "offered language missing from the Debian package" "$tmp/b" "$tmp/Cargo.toml"

    fixture "$tmp/c"
    sed 's/^msgstr "\[Pair\]"$/msgstr ""/' "$tmp/c/xx.po" >"$tmp/c/yy.po"
    rm "$tmp/c/xx.po"
    expect pass "untranslated entry, language not offered" "$tmp/c"
    echo yy >"$tmp/c/LINGUAS"
    expect fail "untranslated entry, language offered" "$tmp/c"

    fixture "$tmp/d"
    echo xx >"$tmp/d/LINGUAS"
    awk '/^msgid "Pair"$/ { print "#, fuzzy" } { print }' "$tmp/d/xx.po" >"$tmp/d/xx.po.new"
    mv "$tmp/d/xx.po.new" "$tmp/d/xx.po"
    expect fail "fuzzy entry, language offered" "$tmp/d"

    fixture "$tmp/e"
    sed 's/{device}: {n}/{devise}: {n}/' "$tmp/e/xx.po" >"$tmp/e/xx.po.new"
    mv "$tmp/e/xx.po.new" "$tmp/e/xx.po"
    expect fail "wrong placeholder, language not offered" "$tmp/e"

    fixture "$tmp/f"
    # The translator's file lost the format flag and a placeholder.
    grep -v '^#, python-brace-format$' "$tmp/f/xx.po" |
        sed 's/^msgstr\[1\] .*/msgstr[1] "[photos]"/' >"$tmp/f/xx.po.new"
    mv "$tmp/f/xx.po.new" "$tmp/f/xx.po"
    expect fail "placeholder dropped from a plural, flag deleted" "$tmp/f"

    fixture "$tmp/g"
    echo xx >"$tmp/g/LINGUAS"
    # The template gained a string after the translation was made.
    printf '\nmsgid "New text"\nmsgstr ""\n' >>"$tmp/g/tether.pot"
    expect fail "offered language behind the template" "$tmp/g"

    fixture "$tmp/h"
    echo zz >"$tmp/h/LINGUAS"
    expect fail "offered language without a file" "$tmp/h"

    fixture "$tmp/i"
    echo xx >"$tmp/i/LINGUAS"
    grep -v '^"Plural-Forms' "$tmp/i/xx.po" >"$tmp/i/xx.po.new"
    mv "$tmp/i/xx.po.new" "$tmp/i/xx.po"
    expect fail "offered language without plural forms in the header" "$tmp/i"

    fixture "$tmp/j"
    printf 'msgid "broken\n' >>"$tmp/j/xx.po"
    expect fail "file with a syntax error" "$tmp/j"

    [ "$failures" -eq 0 ] || {
        echo "check.sh: $failures self-test(s) failed" >&2
        exit 1
    }
    echo "check.sh: self-test passed"
}

case "${1:-}" in
    '')
        if check_dir "$po_dir" "$workspace_dir/crates/tetherd/Cargo.toml"; then
            echo "check.sh: translations ok ($(linguas "$po_dir" | wc -l) offered)"
        else
            echo "check.sh: see the errors above and docs/contributing/translating.md" >&2
            exit 1
        fi
        ;;
    --self-test) self_test ;;
    *)
        echo "usage: $0 [--self-test]" >&2
        exit 2
        ;;
esac
