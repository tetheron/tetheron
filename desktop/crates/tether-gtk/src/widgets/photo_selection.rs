// SPDX-License-Identifier: GPL-3.0-or-later
//! Selection rules of the Photos grid and the texts around selecting and
//! downloading, kept free of widgets so they can be tested without a display.
//!
//! The grid behaves like a file manager and like GNOME Photos at once:
//! Ctrl+click toggles, Shift+click selects a range, the check mark on a tile
//! toggles it, and once anything is selected (or the selection button is
//! on) a plain click toggles too. With nothing selected a plain click opens
//! the photo.

use crate::backend::{SaveMediaProgress, SaveMediaResult};
use crate::i18n::{gettext_f, ngettext_f};

/// What a primary click on a tile does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickEffect {
    /// Download and open the item.
    Open(u32),
    /// Flip the item's selection.
    Toggle(u32),
    /// Add every item from `first` to `last` (inclusive) to the selection.
    SelectRange { first: u32, last: u32 },
}

/// How a tile was clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Click {
    pub ctrl: bool,
    pub shift: bool,
    /// The click hit the tile's check mark.
    pub on_check: bool,
}

/// Selection state that the list model does not keep: whether the user asked
/// for selection mode, and where a Shift+click range starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SelectionLogic {
    /// The selection button is on (or "Select all" was used).
    explicit: bool,
    anchor: Option<u32>,
}

impl SelectionLogic {
    /// Selection mode: clicks toggle instead of opening.
    pub fn selecting(&self, n_selected: u64) -> bool {
        self.explicit || n_selected > 0
    }

    pub fn explicit(&self) -> bool {
        self.explicit
    }

    /// The selection button, "Select all" or Escape.
    pub fn set_explicit(&mut self, on: bool) {
        self.explicit = on;
        if !on {
            self.anchor = None;
        }
    }

    /// The list was reloaded or items were removed: positions are stale.
    pub fn reset_anchor(&mut self) {
        self.anchor = None;
    }

    /// A toggle that did not come from a click (long press, keyboard).
    pub fn toggled(&mut self, pos: u32) {
        self.anchor = Some(pos);
    }

    /// Decide what a primary click at `pos` does, with `n_selected` items
    /// selected before the click.
    pub fn click(&mut self, pos: u32, click: Click, n_selected: u64) -> ClickEffect {
        if click.shift {
            if let Some(anchor) = self.anchor {
                // The anchor stays, so a second Shift+click moves the far end.
                return ClickEffect::SelectRange {
                    first: anchor.min(pos),
                    last: anchor.max(pos),
                };
            }
            self.anchor = Some(pos);
            return ClickEffect::Toggle(pos);
        }
        if click.ctrl || click.on_check || self.selecting(n_selected) {
            self.anchor = Some(pos);
            return ClickEffect::Toggle(pos);
        }
        ClickEffect::Open(pos)
    }
}

/// The items an action applies to: the item under the context menu when it
/// is not part of the selection, the selection otherwise.
pub fn action_targets(selected: &[u32], context: Option<u32>) -> Vec<u32> {
    match context {
        Some(pos) if !selected.contains(&pos) => vec![pos],
        _ => selected.to_vec(),
    }
}

// ---------------------------------------------------------------------------
// Texts (each takes the count, so plural forms can be translated)
// ---------------------------------------------------------------------------

/// Label of the selection bar.
pub fn selected_text(n: u64) -> String {
    // Translators: {n} is the number of selected photos and videos.
    ngettext_f("{n} selected", "{n} selected", n, &[("n", &n)])
}

/// Shown after "Select all" when the phone has more than what is loaded.
pub fn all_loaded_selected_text(loaded: u32) -> String {
    // Translators: an item is a photo or a video.
    ngettext_f(
        "The {n} loaded item is selected. The phone has more in this view.",
        "All {n} loaded items are selected. The phone has more in this view.",
        loaded,
        &[("n", &loaded)],
    )
}

/// Shown while the rest of the view is loaded for "Select everything".
pub fn loading_everything_text(loaded: u32) -> String {
    ngettext_f(
        "Loading the rest of this view. {n} item so far.",
        "Loading the rest of this view. {n} items so far.",
        loaded,
        &[("n", &loaded)],
    )
}

/// Toast once the whole view is loaded and selected.
pub fn everything_selected_text(n: u32) -> String {
    ngettext_f(
        "The {n} item in this view is selected.",
        "All {n} items in this view are selected.",
        n,
        &[("n", &n)],
    )
}

/// Text next to the progress bar.
pub fn progress_text(p: &SaveMediaProgress) -> String {
    let (done, total) = (p.done(), p.total);
    if p.failed == 0 {
        // Translators: progress of a download of photos; {done} and
        // {total} are numbers of items.
        gettext_f(
            "Downloading {done} of {total}",
            &[("done", &done), ("total", &total)],
        )
    } else {
        // Translators: progress of a download of photos; {done} and
        // {total} are numbers of items, {failed} is how many could not be
        // downloaded.
        ngettext_f(
            "Downloading {done} of {total}. {failed} failed so far.",
            "Downloading {done} of {total}. {failed} failed so far.",
            p.failed,
            &[("done", &done), ("total", &total), ("failed", &p.failed)],
        )
    }
}

/// Fraction for the progress bar.
pub fn progress_fraction(p: &SaveMediaProgress) -> f64 {
    if p.total == 0 {
        0.0
    } else {
        f64::from(p.done()) / f64::from(p.total)
    }
}

fn failed_sentence(failed: usize) -> String {
    // Translators: {n} is a number of photos and videos; the sentence
    // follows the summary of a download.
    ngettext_f(
        "{n} could not be downloaded.",
        "{n} could not be downloaded.",
        failed as u64,
        &[("n", &failed)],
    )
}

/// The one-line summary of a finished job. `folder_name` is the last part
/// of the folder's path.
pub fn summary_text(r: &SaveMediaResult, folder_name: &str) -> String {
    let (saved, failed, total) = (r.saved.len(), r.failed.len(), r.total);
    if r.cancelled {
        // Translators: {saved} and {total} are numbers of photos and
        // videos, {folder} is the name of a folder.
        let mut head = ngettext_f(
            "Download cancelled. {saved} of {total} items is in {folder}.",
            "Download cancelled. {saved} of {total} items are in {folder}.",
            saved as u64,
            &[
                ("saved", &saved),
                ("total", &total),
                ("folder", &folder_name),
            ],
        );
        if failed != 0 {
            head.push(' ');
            head.push_str(&failed_sentence(failed));
        }
        return head;
    }
    if failed == 0 {
        // Translators: {n} is a number of photos and videos, {folder} the
        // name of a folder.
        return ngettext_f(
            "Downloaded {n} item to {folder}.",
            "Downloaded {n} items to {folder}.",
            saved as u64,
            &[("n", &saved), ("folder", &folder_name)],
        );
    }
    if saved == 0 {
        return ngettext_f(
            "The item could not be downloaded.",
            "None of the {n} items could be downloaded.",
            failed as u64,
            &[("n", &failed)],
        );
    }
    // Translators: {saved} and {total} are numbers of photos and videos,
    // {folder} is the name of a folder. The plural form follows {total}.
    let mut text = ngettext_f(
        "Downloaded {saved} of {total} items to {folder}.",
        "Downloaded {saved} of {total} items to {folder}.",
        total,
        &[
            ("saved", &saved),
            ("total", &total),
            ("folder", &folder_name),
        ],
    );
    text.push(' ');
    text.push_str(&failed_sentence(failed));
    text
}

/// Heading of the dialog that lists what failed.
pub fn failed_heading(failed: usize) -> String {
    ngettext_f(
        "{n} item was not downloaded",
        "{n} items were not downloaded",
        failed as u64,
        &[("n", &failed)],
    )
}

/// Last component of a folder path, for sentences ("to Tetheron").
pub fn folder_display_name(folder: &str) -> String {
    std::path::Path::new(folder)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| folder.to_owned())
}

/// Where "Download" puts files: the daemon's folder for received files, so
/// photos and files sent from the phone land in the same place. `fallback`
/// is the user's Downloads directory, used when the daemon reports none.
pub fn default_download_folder(daemon_dir: &str, fallback: Option<&std::path::Path>) -> String {
    if !daemon_dir.trim().is_empty() {
        return daemon_dir.to_owned();
    }
    fallback
        .map(|d| d.join("Tetheron").to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::save_media::{FailedMedia, SavedMedia};

    const PLAIN: Click = Click {
        ctrl: false,
        shift: false,
        on_check: false,
    };
    const CTRL: Click = Click {
        ctrl: true,
        ..PLAIN
    };
    const SHIFT: Click = Click {
        shift: true,
        ..PLAIN
    };
    const CHECK: Click = Click {
        on_check: true,
        ..PLAIN
    };

    #[test]
    fn plain_click_opens_until_something_is_selected() {
        let mut s = SelectionLogic::default();
        assert_eq!(s.click(4, PLAIN, 0), ClickEffect::Open(4));
        assert!(!s.selecting(0));
        // Ctrl+click starts a selection without the mode button.
        assert_eq!(s.click(4, CTRL, 0), ClickEffect::Toggle(4));
        assert!(s.selecting(1));
        // From then on a plain click toggles.
        assert_eq!(s.click(7, PLAIN, 1), ClickEffect::Toggle(7));
        // Deselecting everything goes back to opening.
        assert_eq!(s.click(9, PLAIN, 0), ClickEffect::Open(9));
    }

    #[test]
    fn the_check_mark_toggles_without_a_modifier() {
        let mut s = SelectionLogic::default();
        assert_eq!(s.click(2, CHECK, 0), ClickEffect::Toggle(2));
        assert_eq!(s.click(2, CHECK, 1), ClickEffect::Toggle(2));
    }

    #[test]
    fn shift_click_selects_from_the_last_toggled_item() {
        let mut s = SelectionLogic::default();
        assert_eq!(s.click(10, CTRL, 0), ClickEffect::Toggle(10));
        assert_eq!(
            s.click(14, SHIFT, 1),
            ClickEffect::SelectRange {
                first: 10,
                last: 14
            }
        );
        // Backwards, and the anchor has not moved.
        assert_eq!(
            s.click(3, SHIFT, 5),
            ClickEffect::SelectRange { first: 3, last: 10 }
        );
        // A plain toggle moves the anchor.
        assert_eq!(s.click(20, PLAIN, 12), ClickEffect::Toggle(20));
        assert_eq!(
            s.click(22, SHIFT, 13),
            ClickEffect::SelectRange {
                first: 20,
                last: 22
            }
        );
    }

    #[test]
    fn shift_click_without_an_anchor_selects_that_item() {
        let mut s = SelectionLogic::default();
        assert_eq!(s.click(5, SHIFT, 0), ClickEffect::Toggle(5));
        assert_eq!(
            s.click(8, SHIFT, 1),
            ClickEffect::SelectRange { first: 5, last: 8 }
        );
        s.reset_anchor();
        assert_eq!(s.click(1, SHIFT, 4), ClickEffect::Toggle(1));
    }

    #[test]
    fn the_mode_button_makes_clicks_toggle_with_nothing_selected() {
        let mut s = SelectionLogic::default();
        s.set_explicit(true);
        assert!(s.selecting(0));
        assert_eq!(s.click(0, PLAIN, 0), ClickEffect::Toggle(0));
        // Leaving the mode (Escape) forgets the anchor.
        s.set_explicit(false);
        assert!(!s.selecting(0));
        assert_eq!(s.click(6, SHIFT, 0), ClickEffect::Toggle(6));
    }

    #[test]
    fn long_press_sets_the_anchor() {
        let mut s = SelectionLogic::default();
        s.toggled(12);
        assert_eq!(
            s.click(15, SHIFT, 1),
            ClickEffect::SelectRange {
                first: 12,
                last: 15
            }
        );
    }

    #[test]
    fn actions_apply_to_the_context_item_or_the_selection() {
        assert_eq!(action_targets(&[1, 2, 3], None), [1, 2, 3]);
        // Right click inside the selection: the whole selection.
        assert_eq!(action_targets(&[1, 2, 3], Some(2)), [1, 2, 3]);
        // Right click elsewhere: only that item, the selection is kept.
        assert_eq!(action_targets(&[1, 2, 3], Some(9)), [9]);
        assert_eq!(action_targets(&[], Some(4)), [4]);
        assert!(action_targets(&[], None).is_empty());
    }

    fn result(saved: usize, failed: usize, total: u32, cancelled: bool) -> SaveMediaResult {
        SaveMediaResult {
            job_id: "j".into(),
            folder: "/home/u/Downloads/Tetheron".into(),
            total,
            saved: vec![SavedMedia::default(); saved],
            failed: vec![FailedMedia::default(); failed],
            cancelled,
        }
    }

    #[test]
    fn summary_never_counts_failed_items_as_downloaded() {
        assert_eq!(
            summary_text(&result(240, 0, 240, false), "Tetheron"),
            "Downloaded 240 items to Tetheron."
        );
        assert_eq!(
            summary_text(&result(1, 0, 1, false), "Tetheron"),
            "Downloaded 1 item to Tetheron."
        );
        assert_eq!(
            summary_text(&result(238, 2, 240, false), "Tetheron"),
            "Downloaded 238 of 240 items to Tetheron. 2 could not be downloaded."
        );
        assert_eq!(
            summary_text(&result(9, 1, 10, false), "Tetheron"),
            "Downloaded 9 of 10 items to Tetheron. 1 could not be downloaded."
        );
        assert_eq!(
            summary_text(&result(0, 3, 3, false), "Tetheron"),
            "None of the 3 items could be downloaded."
        );
        assert_eq!(
            summary_text(&result(0, 1, 1, false), "Tetheron"),
            "The item could not be downloaded."
        );
        assert_eq!(
            summary_text(&result(12, 0, 240, true), "Tetheron"),
            "Download cancelled. 12 of 240 items are in Tetheron."
        );
        assert_eq!(
            summary_text(&result(1, 2, 240, true), "Tetheron"),
            "Download cancelled. 1 of 240 items is in Tetheron. 2 could not be downloaded."
        );
    }

    #[test]
    fn progress_text_counts_done_items() {
        let mut p = SaveMediaProgress {
            job_id: "j".into(),
            total: 240,
            saved: 12,
            failed: 0,
        };
        assert_eq!(progress_text(&p), "Downloading 12 of 240");
        assert!((progress_fraction(&p) - 0.05).abs() < 1e-9);
        p.failed = 1;
        assert_eq!(progress_text(&p), "Downloading 13 of 240. 1 failed so far.");
        p.failed = 3;
        assert_eq!(progress_text(&p), "Downloading 15 of 240. 3 failed so far.");
        p.total = 0;
        assert_eq!(progress_fraction(&p), 0.0);
    }

    #[test]
    fn count_texts_have_a_singular() {
        assert_eq!(selected_text(1), "1 selected");
        assert_eq!(selected_text(37), "37 selected");
        assert!(all_loaded_selected_text(120).starts_with("All 120 loaded items"));
        assert!(all_loaded_selected_text(1).starts_with("The 1 loaded item "));
        assert!(loading_everything_text(180).contains("180 items"));
        assert_eq!(
            everything_selected_text(300),
            "All 300 items in this view are selected."
        );
        assert_eq!(failed_heading(1), "1 item was not downloaded");
        assert_eq!(failed_heading(4), "4 items were not downloaded");
    }

    #[test]
    fn download_goes_where_received_files_go() {
        let downloads = std::path::Path::new("/home/u/Downloads");
        assert_eq!(
            default_download_folder("/data/FromPhone", Some(downloads)),
            "/data/FromPhone"
        );
        assert_eq!(
            default_download_folder("", Some(downloads)),
            "/home/u/Downloads/Tetheron"
        );
        assert_eq!(default_download_folder(" ", None), "");
        assert_eq!(
            folder_display_name("/home/u/Downloads/Tetheron"),
            "Tetheron"
        );
        assert_eq!(
            folder_display_name("/home/u/Downloads/Tetheron/"),
            "Tetheron"
        );
        assert_eq!(folder_display_name("/"), "/");
    }
}
