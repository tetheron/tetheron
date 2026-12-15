// SPDX-License-Identifier: GPL-3.0-or-later
//! Translated text (ADR-0021). Every string the app shows goes through one
//! of these functions; `desktop/po/extract.py` collects them by name.
//!
//! ```ignore
//! use crate::i18n::{gettext, gettext_f, ngettext_f};
//!
//! button.set_label(&gettext("Pair"));
//! // Translators: {device} is the name of a phone.
//! toast(&gettext_f("Sent to {device}", &[("device", &name)]));
//! label.set_text(&ngettext_f("{n} photo", "{n} photos", count, &[("n", &count)]));
//! ```

use std::path::PathBuf;

// The whole set, whether or not the app uses each one today.
#[allow(unused_imports)]
pub use tether_i18n::{gettext, gettext_f, ngettext, ngettext_f, pgettext, pgettext_f};

/// Follow the session's locale and bind the text domain `tether`. Call
/// first thing in `main`.
pub fn init() -> Option<PathBuf> {
    tether_i18n::init(tether_i18n::Scope::All)
}
