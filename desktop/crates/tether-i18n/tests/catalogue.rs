// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole path with a real catalogue: a `.po` compiled with `msgfmt`
//! into a temporary directory, found through `TETHER_LOCALEDIR`, looked up
//! the way the daemon does (`Scope::Messages`).
//!
//! One test function only: `init` changes the locale of the process.
//! Skipped, with a note, where `msgfmt` is missing or the system has no
//! locale besides C.

use std::process::Command;

use tether_i18n::{gettext, gettext_f, init, ngettext_f, pgettext, Scope, LOCALE_DIR_ENV};

const PO: &str = r#"
msgid ""
msgstr ""
"Language: xx\n"
"MIME-Version: 1.0\n"
"Content-Type: text/plain; charset=UTF-8\n"
"Content-Transfer-Encoding: 8bit\n"
"Plural-Forms: nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);\n"

msgid "Open on phone"
msgstr "«Open on phone»"

msgctxt "call"
msgid "Missed"
msgstr "«Missed, call»"

#, python-brace-format
msgid "Sent {n} of {total} to {device}"
msgstr "«{device}: {total} / {n}»"

#, python-brace-format
msgid "{app} · {n} notification"
msgid_plural "{app} · {n} notifications"
msgstr[0] "«one {n}, {app}»"
msgstr[1] "«few {n}, {app}»"
msgstr[2] "«many {n}, {app}»"
"#;

/// A locale of this system that is not "C", such as `en_GB.utf8`.
fn some_utf8_locale() -> Option<String> {
    let output = Command::new("locale").arg("-a").output().ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|name| {
            let lower = name.to_ascii_lowercase();
            (lower.ends_with(".utf8") || lower.ends_with(".utf-8"))
                && !lower.starts_with("c.")
                && !lower.starts_with("posix")
        })
        .map(str::to_owned)
}

#[test]
fn a_catalogue_is_found_and_used() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let po = dir.path().join("xx.po");
    let mo_dir = dir.path().join("locale/xx/LC_MESSAGES");
    std::fs::create_dir_all(&mo_dir).unwrap();
    std::fs::write(&po, PO).unwrap();
    let compiled = Command::new("msgfmt")
        .arg("--check")
        .arg("-o")
        .arg(mo_dir.join("tether.mo"))
        .arg(&po)
        .status();
    match compiled {
        Ok(status) if status.success() => {}
        Ok(status) => panic!("msgfmt refused the test catalogue: {status}"),
        Err(e) => {
            eprintln!("skipped: msgfmt is not installed ({e})");
            return;
        }
    }

    // gettext translates nothing in the "C" locale (glibc counts C.UTF-8 as
    // that too), so the test needs any other locale the system has.
    let Some(locale) = some_utf8_locale() else {
        eprintln!("skipped: `locale -a` lists no UTF-8 locale besides C");
        return;
    };
    std::env::set_var("LC_ALL", &locale);
    std::env::set_var("LANGUAGE", "xx");
    std::env::set_var(LOCALE_DIR_ENV, dir.path().join("locale"));
    let found = init(Scope::Messages);
    assert_eq!(found.as_deref(), Some(dir.path().join("locale").as_path()));

    assert_eq!(gettext("Open on phone"), "«Open on phone»");
    assert_eq!(pgettext("call", "Missed"), "«Missed, call»");
    // A context the catalogue does not have: the English text.
    assert_eq!(pgettext("message", "Missed"), "Missed");
    // Placeholders in another order than in the English text.
    assert_eq!(
        gettext_f(
            "Sent {n} of {total} to {device}",
            &[("n", &2), ("total", &5), ("device", &"Pixel")]
        ),
        "«Pixel: 5 / 2»"
    );
    // Three plural forms.
    let summary = |n: u32| {
        ngettext_f(
            "{app} · {n} notification",
            "{app} · {n} notifications",
            n,
            &[("app", &"Mail"), ("n", &n)],
        )
    };
    assert_eq!(summary(1), "«one 1, Mail»");
    assert_eq!(summary(3), "«few 3, Mail»");
    assert_eq!(summary(5), "«many 5, Mail»");
    assert_eq!(summary(21), "«one 21, Mail»");
    // Not in the catalogue: unchanged.
    assert_eq!(gettext("Not translated"), "Not translated");
}
