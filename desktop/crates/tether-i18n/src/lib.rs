// SPDX-License-Identifier: GPL-3.0-or-later
//! Translated text for the daemon and the desktop app (ADR-0021).
//!
//! The text is written in English in the source and looked up at run time in
//! a gettext catalogue of the text domain [`DOMAIN`]:
//! `<locale dir>/<language>/LC_MESSAGES/tether.mo`. Without a catalogue for
//! the session's language every function returns the English text.
//!
//! `desktop/po/extract.py` finds the text by the names of the functions
//! below, so the message arguments must be string literals:
//!
//! ```ignore
//! gettext("Pair")
//! pgettext("call", "Missed")
//! ngettext("Delete photo?", "Delete photos?", count)
//! gettext_f("Sent to {device}", &[("device", &name)])
//! ngettext_f("{n} photo", "{n} photos", count, &[("n", &count)])
//! ```
//!
//! A comment that starts with `Translators:` and stands before the call is
//! copied into the template.

use std::fmt::Display;
use std::path::PathBuf;

use gettextrs::LocaleCategory;

/// The gettext text domain. It keeps the project's first name, like the
/// programs and the D-Bus names.
pub const DOMAIN: &str = "tether";

/// Overrides where the catalogues are looked for (a directory with
/// `<language>/LC_MESSAGES/tether.mo` below it).
pub const LOCALE_DIR_ENV: &str = "TETHER_LOCALEDIR";

/// Which parts of the process follow the session's locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Everything (`LC_ALL`), as GTK does for an app.
    All,
    /// Only the language of messages (`LC_MESSAGES`), for the daemon: number
    /// and date formats of the C library stay as they were.
    Messages,
}

/// Take the locale from the environment and bind the text domain. Returns
/// the directory the catalogues are read from, or `None` for the C library's
/// default (`/usr/share/locale`).
///
/// Call it once, first thing in `main`, while the process has one thread:
/// `setlocale` must not run beside code that reads the locale.
pub fn init(scope: Scope) -> Option<PathBuf> {
    let category = match scope {
        Scope::All => LocaleCategory::LcAll,
        Scope::Messages => LocaleCategory::LcMessages,
    };
    // An unknown locale in the environment leaves the "C" locale in place:
    // English text, as before.
    // SAFETY: the caller runs this before it starts other threads (see
    // above), so nothing reads the locale while it changes.
    unsafe {
        gettextrs::setlocale(category, "");
    }
    let dir = locale_dir();
    if let Some(dir) = &dir {
        let _ = gettextrs::bindtextdomain(DOMAIN, dir.as_os_str());
    }
    // Rust strings are UTF-8 whatever the locale's character set is.
    let _ = gettextrs::bind_textdomain_codeset(DOMAIN, "UTF-8");
    let _ = gettextrs::textdomain(DOMAIN);
    dir
}

/// Where the catalogues are: [`LOCALE_DIR_ENV`] when it is set, else
/// `../share/locale` seen from the directory of the running program, when
/// that exists. This finds them for `/usr/bin`, `/usr/local/bin`, inside
/// the AppImage and for `target/debug` (`desktop/po/compile.sh` writes to
/// `target/share/locale`).
fn locale_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(LOCALE_DIR_ENV).filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let dir = exe.parent()?.parent()?.join("share/locale");
    dir.is_dir().then_some(dir)
}

/// The translation of `msgid`.
pub fn gettext(msgid: &str) -> String {
    gettextrs::gettext(msgid)
}

/// The translation of `msgid` in the context `msgctxt`, for a word that
/// needs two translations ("Missed" for a call, for a message).
pub fn pgettext(msgctxt: &str, msgid: &str) -> String {
    gettextrs::pgettext(msgctxt, msgid)
}

/// The translation of `msgid` or `msgid_plural` in the plural form the
/// language uses for `n`.
pub fn ngettext(msgid: &str, msgid_plural: &str, n: impl Into<u64>) -> String {
    gettextrs::ngettext(msgid, msgid_plural, plural_number(n.into()))
}

/// [`gettext`], then every `{name}` replaced by its value from `args`.
/// Translators can move and repeat the placeholders.
pub fn gettext_f(msgid: &str, args: &[(&str, &dyn Display)]) -> String {
    debug_assert_placeholders(msgid, args);
    fill(&gettext(msgid), args)
}

/// [`pgettext`] with placeholders, see [`gettext_f`].
pub fn pgettext_f(msgctxt: &str, msgid: &str, args: &[(&str, &dyn Display)]) -> String {
    debug_assert_placeholders(msgid, args);
    fill(&pgettext(msgctxt, msgid), args)
}

/// [`ngettext`] with placeholders, see [`gettext_f`]. The number is not
/// filled in by itself: pass it as an argument too, usually as `{n}`.
pub fn ngettext_f(
    msgid: &str,
    msgid_plural: &str,
    n: impl Into<u64>,
    args: &[(&str, &dyn Display)],
) -> String {
    debug_assert_placeholders(msgid_plural, args);
    fill(&ngettext(msgid, msgid_plural, n), args)
}

/// gettext counts with a C `unsigned long` that the binding takes as `u32`.
/// Larger numbers are folded so that the last six digits, which every plural
/// rule looks at, stay the same.
fn plural_number(n: u64) -> u32 {
    u32::try_from(n).unwrap_or((n % 1_000_000 + 1_000_000) as u32)
}

/// Replace each `{name}` that `args` has a value for. Other braces stay as
/// they are, and a value is never looked at again, so it may contain braces.
fn fill(text: &str, args: &[(&str, &dyn Display)]) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let value = after.find('}').and_then(|close| {
            let name = &after[..close];
            args.iter()
                .find(|(arg, _)| *arg == name)
                .map(|(_, value)| (close, value))
        });
        match value {
            Some((close, value)) => {
                let _ = write!(out, "{value}");
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// In debug builds: the English text must use every argument it is given.
fn debug_assert_placeholders(msgid: &str, args: &[(&str, &dyn Display)]) {
    if cfg!(debug_assertions) {
        for (name, _) in args {
            debug_assert!(
                msgid.contains(&format!("{{{name}}}")),
                "the text {msgid:?} has no placeholder {{{name}}}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_replaces_named_placeholders_in_any_order() {
        let args: &[(&str, &dyn Display)] = &[("n", &3), ("device", &"Pixel")];
        assert_eq!(fill("{n} files to {device}", args), "3 files to Pixel");
        assert_eq!(fill("{device}: {n} / {n}", args), "Pixel: 3 / 3");
    }

    #[test]
    fn fill_leaves_unknown_and_unbalanced_braces() {
        let args: &[(&str, &dyn Display)] = &[("n", &1)];
        assert_eq!(fill("{x} {n} } {", args), "{x} 1 } {");
        assert_eq!(fill("{{n}", args), "{1");
        assert_eq!(fill("no placeholders", args), "no placeholders");
    }

    #[test]
    fn fill_does_not_expand_values() {
        let args: &[(&str, &dyn Display)] = &[("a", &"{b}"), ("b", &"x")];
        assert_eq!(fill("{a} {b}", args), "{b} x");
    }

    #[test]
    fn without_a_catalogue_the_english_text_comes_back() {
        assert_eq!(gettext("Pair"), "Pair");
        assert_eq!(pgettext("call", "Missed"), "Missed");
        assert_eq!(ngettext("one", "many", 1u32), "one");
        assert_eq!(ngettext("one", "many", 2u32), "many");
        assert_eq!(
            ngettext_f("{n} photo", "{n} photos", 5u32, &[("n", &5)]),
            "5 photos"
        );
        assert_eq!(
            gettext_f("Sent to {device}", &[("device", &"Pixel")]),
            "Sent to Pixel"
        );
    }

    #[test]
    fn large_counts_keep_their_last_digits() {
        assert_eq!(plural_number(7), 7);
        assert_eq!(plural_number(u64::from(u32::MAX)), u32::MAX);
        assert_eq!(plural_number(5_000_000_021), 1_000_021);
    }
}
