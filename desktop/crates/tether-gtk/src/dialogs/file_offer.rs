// SPDX-License-Identifier: GPL-3.0-or-later
//! Incoming file offer (`Daemon1.FileOffered`, only when `AutoAcceptFiles` is
//! off) → `AcceptFileOffer`.

use adw::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::OfferedFile;
use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::models::DeviceObject;
use crate::util;

pub struct FileOfferDialog;

impl FileOfferDialog {
    /// Build the alert dialog; call `.present(Some(&window))` on the result.
    pub fn build(dev: &DeviceObject, transfer_id: &str, files: &[OfferedFile]) -> adw::AlertDialog {
        let total: u64 = files.iter().map(|f| f.size).sum();
        let n = files.len() as u64;
        // Translators: {device} is the name of a phone, {n} the number of files.
        let heading = ngettext_f(
            "{device} wants to send a file",
            "{device} wants to send {n} files",
            n,
            &[("device", &dev.name()), ("n", &n)],
        );
        let download_dir = TetherApplication::default()
            .daemon_info()
            .map(|i| i.download_dir)
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "~/Downloads/Tether".to_owned());
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            // Translators: {size} is a file size such as "3.4 MB", {folder} a
            // folder path.
            .body(gettext_f(
                "{size} in total. Accepted files are saved to {folder}.",
                &[
                    ("size", &util::format_size(total)),
                    ("folder", &download_dir),
                ],
            ))
            .close_response("decline")
            .default_response("accept")
            .build();

        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        for f in files.iter().take(6) {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&f.name))
                .subtitle(util::format_size(f.size))
                .build();
            let icon = gtk::Image::from_icon_name(util::mime_icon_name(&f.mime));
            row.add_prefix(&icon);
            list.append(&row);
        }
        if files.len() > 6 {
            let more = (files.len() - 6) as u64;
            // Translators: last row of a list of files; {n} files are not listed.
            let row = adw::ActionRow::builder()
                .title(ngettext_f(
                    "and {n} more",
                    "and {n} more",
                    more,
                    &[("n", &more)],
                ))
                .build();
            row.add_css_class("dim-label");
            list.append(&row);
        }
        dialog.set_extra_child(Some(&list));
        dialog.add_response("decline", &gettext("Decline"));
        dialog.add_response("accept", &gettext("Accept"));
        dialog.set_response_appearance("accept", adw::ResponseAppearance::Suggested);

        let device_id = dev.id();
        let transfer_id = transfer_id.to_owned();
        dialog.connect_response(None, move |_, response| {
            let accept = response == "accept";
            let app = TetherApplication::default();
            let backend = app.backend();
            let device_id = device_id.clone();
            let transfer_id = transfer_id.clone();
            glib::spawn_future_local(async move {
                if let Err(e) = backend
                    .accept_file_offer(&device_id, &transfer_id, accept)
                    .await
                {
                    app.toast(&gettext_f(
                        "Could not answer the file offer: {error}",
                        &[("error", &e)],
                    ));
                } else if accept {
                    app.toast(&gettext("Receiving files…"));
                }
            });
        });
        dialog
    }
}
