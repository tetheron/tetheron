// SPDX-License-Identifier: GPL-3.0-or-later
//! Incoming file offer (`Daemon1.FileOffered`, only when `AutoAcceptFiles` is
//! off) → `AcceptFileOffer`.

use adw::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::OfferedFile;
use crate::models::DeviceObject;
use crate::util;

pub struct FileOfferDialog;

impl FileOfferDialog {
    /// Build the alert dialog; call `.present(Some(&window))` on the result.
    pub fn build(dev: &DeviceObject, transfer_id: &str, files: &[OfferedFile]) -> adw::AlertDialog {
        let total: u64 = files.iter().map(|f| f.size).sum();
        let heading = match files.len() {
            1 => format!("{} wants to send a file", dev.name()),
            n => format!("{} wants to send {n} files", dev.name()),
        };
        let download_dir = TetherApplication::default()
            .daemon_info()
            .map(|i| i.download_dir)
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "~/Downloads/Tether".to_owned());
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(format!(
                "{} in total. Accepted files are saved to {}.",
                util::format_size(total),
                download_dir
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
            let row = adw::ActionRow::builder()
                .title(format!("and {} more", files.len() - 6))
                .build();
            row.add_css_class("dim-label");
            list.append(&row);
        }
        dialog.set_extra_child(Some(&list));
        dialog.add_response("decline", "Decline");
        dialog.add_response("accept", "Accept");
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
                    app.toast(&format!("Could not answer the file offer: {e}"));
                } else if accept {
                    app.toast("Receiving files…");
                }
            });
        });
        dialog
    }
}
