// SPDX-License-Identifier: GPL-3.0-or-later
//! "Pair by QR" dialog: calls `GeneratePairingQr`, renders the URI, cancels on close.

use std::cell::Cell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use tracing::warn;

use crate::application::TetherApplication;
use crate::i18n::{gettext, gettext_f};
use crate::widgets::QrPaintable;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct QrDialog {
        pub picture: gtk::Picture,
        pub frame: gtk::Box,
        pub spinner: gtk::Spinner,
        pub status_label: gtk::Label,
        pub name_label: gtk::Label,
        pub uri_label: gtk::Label,
        pub refresh_button: gtk::Button,
        /// Set once pairing started/finished so closing does not cancel the QR.
        pub keep_on_close: Cell<bool>,
        pub generation: Cell<u32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for QrDialog {
        const NAME: &'static str = "TetherQrDialog";
        type Type = super::QrDialog;
        type ParentType = adw::Dialog;
    }

    impl ObjectImpl for QrDialog {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }
    }
    impl WidgetImpl for QrDialog {}
    impl AdwDialogImpl for QrDialog {
        fn closed(&self) {
            if !self.keep_on_close.get() {
                let backend = TetherApplication::default().backend();
                glib::spawn_future_local(async move {
                    if let Err(e) = backend.cancel_pairing_qr().await {
                        warn!("CancelPairingQr failed: {e}");
                    }
                });
            }
            self.parent_closed();
        }
    }
}

glib::wrapper! {
    pub struct QrDialog(ObjectSubclass<imp::QrDialog>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl Default for QrDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl QrDialog {
    pub fn new() -> Self {
        let dialog: Self = glib::Object::builder()
            .property("title", gettext("Pair by QR"))
            .property("content-width", 420)
            .build();
        dialog.generate();
        dialog
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let header = adw::HeaderBar::new();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
        content.set_margin_top(12);
        content.set_margin_bottom(24);
        content.set_margin_start(24);
        content.set_margin_end(24);
        content.set_halign(gtk::Align::Fill);

        imp.frame.set_orientation(gtk::Orientation::Vertical);
        imp.frame.add_css_class("qr-frame");
        imp.frame.set_halign(gtk::Align::Center);
        imp.picture.set_can_shrink(true);
        imp.picture.set_content_fit(gtk::ContentFit::Contain);
        imp.picture.set_size_request(320, 320);
        imp.picture.set_halign(gtk::Align::Center);
        imp.spinner.set_size_request(48, 48);
        imp.spinner.set_halign(gtk::Align::Center);
        imp.spinner.set_valign(gtk::Align::Center);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&imp.picture));
        overlay.add_overlay(&imp.spinner);
        imp.frame.append(&overlay);
        content.append(&imp.frame);

        imp.name_label.add_css_class("title-3");
        imp.name_label.set_justify(gtk::Justification::Center);
        imp.name_label.set_wrap(true);
        content.append(&imp.name_label);

        // Translators: "Scan QR" is a button in the Tetheron phone app.
        let steps = gtk::Label::new(Some(&gettext(
            "Open Tetheron on your phone and tap Scan QR. The phone connects and pairs, with no code to compare. This is the recommended way to pair.",
        )));
        steps.set_justify(gtk::Justification::Center);
        steps.set_wrap(true);
        content.append(&steps);

        imp.status_label.add_css_class("dim-label");
        imp.status_label.set_justify(gtk::Justification::Center);
        imp.status_label.set_wrap(true);
        content.append(&imp.status_label);

        imp.uri_label.add_css_class("caption");
        imp.uri_label.add_css_class("dim-label");
        imp.uri_label.set_selectable(true);
        imp.uri_label.set_wrap(true);
        imp.uri_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        imp.uri_label.set_visible(false);
        content.append(&imp.uri_label);

        // Translators: "Pair with a Code" is a button of this app.
        let alternative = gtk::Label::new(Some(&gettext(
            "If the phone cannot scan, select it in the sidebar and choose Pair with a Code.",
        )));
        alternative.add_css_class("caption");
        alternative.add_css_class("dim-label");
        alternative.set_justify(gtk::Justification::Center);
        alternative.set_wrap(true);
        content.append(&alternative);

        // Translators: button that makes a new pairing QR code.
        imp.refresh_button.set_label(&gettext("New code"));
        imp.refresh_button.set_tooltip_text(Some(&gettext(
            "Generate a fresh QR (the previous one stops working)",
        )));
        imp.refresh_button.add_css_class("pill");
        imp.refresh_button.set_halign(gtk::Align::Center);
        let dialog = self.clone();
        imp.refresh_button
            .connect_clicked(move |_| dialog.generate());
        content.append(&imp.refresh_button);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&content)
            .build();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&scroller));
        self.set_child(Some(&view));
    }

    /// Ask the daemon for a fresh pairing URI and render it.
    pub fn generate(&self) {
        let imp = self.imp();
        let gen = imp.generation.get().wrapping_add(1);
        imp.generation.set(gen);
        imp.spinner.set_visible(true);
        imp.spinner.set_spinning(true);
        imp.picture.set_paintable(gtk::gdk::Paintable::NONE);
        imp.status_label
            .set_text(&gettext("Generating a single-use code…"));
        imp.refresh_button.set_sensitive(false);
        imp.keep_on_close.set(false);

        let app = TetherApplication::default();
        let backend = app.backend();
        let self_name = app.daemon_info().map(|i| i.self_name).unwrap_or_default();
        imp.name_label.set_text(&if self_name.is_empty() {
            gettext("This computer")
        } else {
            // Translators: {name} is the name of this computer.
            gettext_f("This computer: {name}", &[("name", &self_name)])
        });

        let dialog = self.clone();
        glib::spawn_future_local(async move {
            let result = backend.generate_pairing_qr().await;
            let imp = dialog.imp();
            if imp.generation.get() != gen {
                return; // superseded
            }
            imp.spinner.set_spinning(false);
            imp.spinner.set_visible(false);
            imp.refresh_button.set_sensitive(true);
            match result {
                Ok(uri) => match QrPaintable::new(&uri) {
                    Some(paintable) => {
                        imp.picture.set_paintable(Some(&paintable));
                        imp.status_label.set_text(&gettext(
                            "Valid for 5 minutes. Keep this window open while scanning.",
                        ));
                        imp.uri_label.set_text(&uri);
                        imp.uri_label.set_visible(false);
                    }
                    None => {
                        imp.status_label
                            .set_text(&gettext("Could not render the QR code."));
                        imp.uri_label.set_text(&uri);
                        imp.uri_label.set_visible(true);
                    }
                },
                Err(e) => {
                    imp.status_label.set_text(&gettext_f(
                        "Could not create a pairing code: {error}",
                        &[("error", &e)],
                    ));
                }
            }
        });
    }

    /// Called on `QrPairingStarted`.
    pub fn set_pairing_started(&self, device_name: &str) {
        let imp = self.imp();
        imp.keep_on_close.set(true);
        imp.spinner.set_visible(true);
        imp.spinner.set_spinning(true);
        imp.picture.set_opacity(0.25);
        imp.refresh_button.set_sensitive(false);
        imp.status_label.set_text(&if device_name.is_empty() {
            gettext("Phone connected, pairing…")
        } else {
            // Translators: {device} is the name of a phone.
            gettext_f("{device} connected, pairing…", &[("device", &device_name)])
        });
    }
}
