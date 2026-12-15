# ADR-0021: Localisation of the desktop app and the daemon with gettext

- Status: accepted
- Date: 2026-12-14
- Deciders: maintainer, after issue 13 (volunteers for Russian and Italian)
- Tags: `linux`, `gtk`, `packaging`, `translation`

## Context

All text of the desktop app (`tether`) and of the daemon's notifications was
written in English inside the Rust source. Issue 13 asks how to add a
language; the reporter suggests `.po` files, the format translators on Linux
know and have editors for. The Android app got string resources and a
translation policy the same day
([Translate Tetheron](../contributing/translating.md)); the desktop needs the
same policy with its own tools.

What the choice has to satisfy:

- **GTK and libadwaita translate their own text with gettext** (file
  dialogs, the shortcuts and About dialogs, "Cancel" in stock dialogs), from
  the locale the process sets with `setlocale`. An app that used another
  mechanism for its own text could show two languages when the two disagree
  about the session's language.
- **Plural forms.** Russian has three, and the daemon's notification groups
  and the photo and file counters all count things.
- **Three ways to install**, with three prefixes: the `.deb` under `/usr`,
  the tarball under `/usr/local` or any `--prefix`, and the AppImage, whose
  mount point changes at every start. The programs find nothing else by
  prefix today: the daemon's helper script has a fixed path with an
  environment override (`TETHER_WEBCAM_SETUP`).
- **The daemon is a systemd user service** and has `#![forbid(unsafe_code)]`.
- **Extraction.** `xgettext` reads Rust from gettext 0.24 on. The release
  machine and CI run Ubuntu 24.04, which has gettext 0.21. Reading Rust as C
  (`--language=C --keyword=…`) loses text silently: a lifetime (`'a`) opens
  a character literal that swallows the rest of the line, `\u{…}` escapes
  are not understood, and a string continued with `\` at the end of a line
  gets a different msgid from the one the program looks up.
- The licence is GPL-3.0-or-later and `desktop/deny.toml` lists what may be
  combined with it.

## Decision

We use **gettext** with the text domain **`tether`**, through the crate
**`gettext-rs` 0.9 with the feature `gettext-system`**, which calls the
gettext functions of the C library. The crate and its dependency
`locale_config` are MIT. With the feature set nothing is compiled or linked
besides glibc, so no build dependency is added. Without it the crate would
build its own copy of GNU gettext; the feature is set in the one place that
names the crate.

### In the code

- A crate `tether-i18n` holds the binding. `tether-gtk` re-exports it as
  `crate::i18n`; `tetherd` uses it directly. `tether-cli` stays English: its
  output is parsed by scripts.
- Functions: `gettext`, `pgettext`, `ngettext`, and the same three with
  placeholders, `gettext_f`, `pgettext_f`, `ngettext_f`. Placeholders are
  named, `{device}`, `{n}`, and filled from a list of pairs, so a
  translation can reorder or repeat them. `format!` is never applied to a
  translated string. Text is never kept in a constant: a function returns
  it, so that it is looked up when it is shown.
- `tether_i18n::init` runs first in `main`, before any thread starts,
  because `setlocale` is not safe beside readers (the one `unsafe` block of
  the feature is there; `tetherd` keeps `forbid(unsafe_code)` and builds its
  tokio runtime by hand after the call). The app sets `LC_ALL`, as GTK does
  again in its own start-up; the daemon sets only `LC_MESSAGES`. The codeset
  of the domain is bound to UTF-8.
- **Where the catalogues are found:** the directory in `TETHER_LOCALEDIR`
  when it is set; else `../share/locale` seen from the directory of the
  running program, when it exists; else the C library's default,
  `/usr/share/locale`. One rule covers `/usr/bin`, `/usr/local/bin`, a
  custom prefix, `usr/bin` inside the AppImage and `target/debug`.
- **The daemon's language** is that of the user's systemd manager. Checked
  on Linux Mint 22.2 (systemd 255): `systemctl --user show-environment` has
  `LANG` and `LANGUAGE` from `/etc/default/locale`, and the unit adds only
  `RUST_LOG`. A daemon started by D-Bus activation goes through the same
  unit. After the user changes the session language the daemon follows at
  the next login.

### Extraction and the template

`desktop/po/update-pot.sh` writes `desktop/po/tether.pot`, and with
`--check` fails when the committed file differs. It has two parts:

- `desktop/po/extract.py` reads the Rust sources of `tether-gtk`,
  `tetherd` and `tether-distro` (the package hints both show) with a small lexer (strings, raw strings, escapes, comments,
  lifetimes) and collects the calls of the functions above by name. A
  message argument that is not one string literal is an error, so text that
  could never be translated does not get in. A comment that starts with
  `Translators:` before the call goes into the template. Messages of the
  `_f` functions get the flag `python-brace-format`, whose `{name}` syntax
  is ours; `msgfmt --check-format` then compares the placeholders of every
  translation with the English text.
- `xgettext` reads the desktop entry and the AppStream metainfo, the same
  way `msgfmt --desktop` and `msgfmt --xml` look the text up again.

The template has no creation date and its references name files without
line numbers, so it changes only when text changes.

### Policy and packaging

- `desktop/po/<language>.po`, one per language. `desktop/po/LINGUAS` lists
  the languages that are offered. A partial `.po` may be merged; only
  listed languages are compiled and installed, and those must be complete.
- `desktop/po/check.sh` enforces it without network: every `.po`, listed or
  not, is brought up to the current template and must keep the placeholders;
  a listed language must pass `msgfmt --check` and have no untranslated and
  no fuzzy entry; the Debian package must install exactly the listed
  languages. `--self-test` shows on temporary files that each rule fails
  when it should. CI runs both and the template check.
- `desktop/po/compile.sh` writes `target/share`: `locale/<language>/LC_MESSAGES/tether.mo`
  for the listed languages, and the desktop entry and the metainfo with the
  translations merged in. With an empty `LINGUAS` it copies the two files
  and needs no gettext tools. All three packages take the files from there:
  cargo-deb through its asset list (one line per language, because cargo-deb
  refuses a glob that matches nothing), `build-tarball.sh` with `install.sh`
  (which installs the catalogues the tarball has and removes
  `share/locale/*/LC_MESSAGES/tether.mo` under its prefix), and
  `build-appimage.sh`.
- **AppImage:** Tetheron's catalogues are inside. The catalogues of GTK and
  libadwaita are not: the bundled libraries read them from the system's
  `/usr/share/locale`, so their text is translated where the system has
  GTK 4 with that language installed, and English elsewhere.
- A developer tries a language, complete or not, with
  `desktop/po/compile.sh ru && LANGUAGE=ru cargo run -p tether-gtk`.

## Consequences

### Positive

- Translators work with `.po` files and the editors they know (Poedit,
  GNOME Translation Editor, Lokalize), with plural forms and comments.
- One locale decides the language of the app's text and of GTK's.
- A translation with a missing or misspelt placeholder cannot be merged, and
  a half-translated language is never shown.
- No new build dependency for the programs; `gettext` is needed only by the
  checks and when a language is packaged.

### Negative / risks

- The extractor is our own code, about 300 lines of Python. It is strict
  rather than clever: it knows the six function names and nothing else.
  When CI has gettext 0.24 or newer, `xgettext --language=Rust` with the
  same names as keywords can replace it; the call sites need no change.
- gettext switches translations off in the "C" locale (and in `C.UTF-8`). A session whose
  locale is not installed on the system (`locale -a`) shows English even
  when `LANGUAGE` names a language.
- Text the daemon sends to the app (state details, error messages) is in the
  daemon's language. Both run in the same session, so they agree, except
  between a changed session language and the next login. `tether-cli`
  prints such daemon messages as it receives them.
- Each new language needs a line in `crates/tetherd/Cargo.toml`. `check.sh`
  fails when it is missing.
- The metainfo rules come from the `appstream` package, so `update-pot.sh`
  can give another result with another version of it. CI's Ubuntu 24.04 is
  the reference.
- The English text itself still says "Tether" in places. Changing it later
  changes msgids and makes the translations of those strings fuzzy.

## Alternatives considered

- **Pure-Rust `.mo` reader (`gettext` crate).** No C library involved and no
  `setlocale`, but the app would have to work out the language list from
  `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and `LANG` by itself and could
  disagree with what GTK's own text uses. It gains nothing for packaging:
  the `.mo` files and their directory are needed all the same.
- **Fluent.** Better grammar handling than gettext, but its `.ftl` files are
  not what the volunteers asked for, few translation tools read them, the
  English text moves out of the source into message ids, and GTK's own text
  would still come from gettext.
- **Own FFI declarations for the gettext functions of glibc.** No crate, but
  `unsafe` in every caller, which `tetherd` forbids.
- **`xgettext --language=C` on the Rust sources.** Loses or alters text
  silently, as described in Context.
- **`xgettext --language=Rust` now.** Needs gettext 0.24 on every machine
  that runs the template check; Ubuntu 24.04 has 0.21.
- **Bundling the catalogues of GTK and libadwaita in the AppImage.** On
  Ubuntu they are in language packs that the build machine does not have,
  and the bundled libraries look in `/usr/share/locale`, not in the image.

## Notes

- Translator guide: [Translate Tetheron](../contributing/translating.md).
- The Android app uses string resources and the same policy.
- Revisit the extractor when the release machine has gettext 0.24 or newer.
