// SPDX-License-Identifier: GPL-3.0-or-later
//! "Add device by address" dialog → `AddManualAddress`.

use adw::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::i18n::{gettext, gettext_f};

pub struct AddAddressDialog;

impl AddAddressDialog {
    /// Build the alert dialog; call `.present(Some(&window))` on the result.
    pub fn build() -> adw::AlertDialog {
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Add device by address"))
            .body(gettext("Enter the phone's IP address or host name. The port defaults to 7360. Tetheron dials it right away and remembers it for later."))
            .close_response("cancel")
            .default_response("add")
            .build();
        let entry = adw::EntryRow::builder()
            // Translators: network address (IP address or host name) of the phone.
            .title(gettext("Address"))
            .activates_default(true)
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        list.append(&entry);
        dialog.set_extra_child(Some(&list));
        dialog.add_response("cancel", &gettext("Cancel"));
        dialog.add_response("add", &gettext("Add"));
        dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("add", false);

        let d = dialog.clone();
        entry.connect_changed(move |e| {
            let text = e.text();
            d.set_response_enabled("add", is_plausible_address(text.trim()));
        });

        let entry_for_response = entry.clone();
        dialog.connect_response(Some("add"), move |dialog, _| {
            let address = entry_for_response.text().trim().to_owned();
            if address.is_empty() {
                return;
            }
            let app = TetherApplication::default();
            let backend = app.backend();
            let dialog = dialog.clone();
            glib::spawn_future_local(async move {
                match backend.add_manual_address(&address).await {
                    // Translators: {address} is an IP address or host name.
                    Ok(()) => app.toast(&gettext_f(
                        "Connecting to {address}…",
                        &[("address", &address)],
                    )),
                    // Translators: {address} is an IP address or host name.
                    Err(e) => app.toast(&gettext_f(
                        "Could not add {address}: {error}",
                        &[("address", &address), ("error", &e)],
                    )),
                }
                let _ = dialog;
            });
        });
        dialog
    }
}

/// Cheap sanity check: non-empty, no spaces, optional `:port`.
fn is_plausible_address(s: &str) -> bool {
    if s.is_empty() || s.contains(char::is_whitespace) {
        return false;
    }
    match s.rsplit_once(':') {
        // `[::1]:7360` / `host:7360`
        Some((host, port)) if !host.contains(':') || host.ends_with(']') => {
            !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0)
        }
        // bare IPv6 or host without port
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::is_plausible_address;

    #[test]
    fn address_validation() {
        assert!(is_plausible_address("192.168.1.42"));
        assert!(is_plausible_address("192.168.1.42:7360"));
        assert!(is_plausible_address("phone.local"));
        assert!(is_plausible_address("[fe80::1]:7360"));
        assert!(is_plausible_address("fe80::1"));
        assert!(!is_plausible_address(""));
        assert!(!is_plausible_address("192.168.1.42:abc"));
        assert!(!is_plausible_address("192.168.1.42:0"));
        assert!(!is_plausible_address("has space"));
    }
}
