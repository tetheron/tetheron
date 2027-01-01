// SPDX-License-Identifier: GPL-3.0-or-later
//! "Set up call audio" dialog: follows `BluetoothPairing(stage, detail)`
//! through powering → discovering → pairing → confirm (6-digit passkey,
//! "Confirm the same code on your phone") → connecting → done / failed.
//! Closing the dialog does not cancel the daemon's flow (there is no cancel
//! method); a later `confirm` stage re-opens it.

use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::BtPairingStage;
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;

/// Number of dots in the step indicator (powering … connecting).
const STEPS: u32 = 4;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct BtPairingDialog {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub icon: gtk::Image,
        pub title: gtk::Label,
        pub body: gtk::Label,
        pub spinner: gtk::Spinner,
        pub passkey: gtk::Label,
        pub dots: gtk::Box,
        pub primary: gtk::Button,
        pub retry: gtk::Button,
        pub stage: Cell<Option<BtPairingStage>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BtPairingDialog {
        const NAME: &'static str = "TetherBtPairingDialog";
        type Type = super::BtPairingDialog;
        type ParentType = adw::Dialog;
    }

    impl ObjectImpl for BtPairingDialog {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }

        fn dispose(&self) {
            if let Some(dev) = self.device.get() {
                for id in self.handlers.borrow_mut().drain(..) {
                    dev.disconnect(id);
                }
            }
        }
    }
    impl WidgetImpl for BtPairingDialog {}
    impl AdwDialogImpl for BtPairingDialog {}
}

glib::wrapper! {
    pub struct BtPairingDialog(ObjectSubclass<imp::BtPairingDialog>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl BtPairingDialog {
    pub fn new(device: &DeviceObject) -> Self {
        let dialog: Self = glib::Object::builder()
            .property("title", gettext("Set up call audio"))
            .property("content-width", 420)
            .build();
        let imp = dialog.imp();
        imp.device.set(device.clone()).expect("fresh dialog");
        let weak = dialog.downgrade();
        let id = device.connect_bluetooth_pairing(move |_, stage, detail| {
            if let Some(d) = weak.upgrade() {
                d.set_stage(BtPairingStage::parse(stage), detail);
            }
        });
        imp.handlers.borrow_mut().push(id);
        // The daemon may finish without a `done` (e.g. already bonded).
        let weak = dialog.downgrade();
        let id = device.connect_notify_local(Some("bt-state"), move |dev, _| {
            if let Some(d) = weak.upgrade() {
                if dev.bt_state_enum().is_connected()
                    && d.imp().stage.get() != Some(BtPairingStage::Done)
                {
                    d.set_stage(BtPairingStage::Done, "");
                }
            }
        });
        imp.handlers.borrow_mut().push(id);
        dialog.show_intro();
        dialog
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        root.set_margin_top(12);
        root.set_margin_bottom(24);
        root.set_margin_start(24);
        root.set_margin_end(24);

        imp.icon.set_icon_name(Some("bluetooth-symbolic"));
        imp.icon.set_pixel_size(64);
        imp.icon.add_css_class("bt-pairing-icon");
        imp.icon.set_margin_bottom(6);
        root.append(&imp.icon);

        imp.title.add_css_class("title-2");
        imp.title.set_wrap(true);
        imp.title.set_justify(gtk::Justification::Center);
        root.append(&imp.title);

        imp.body.set_wrap(true);
        imp.body.set_justify(gtk::Justification::Center);
        imp.body.set_max_width_chars(40);
        imp.body.add_css_class("dim-label");
        root.append(&imp.body);

        imp.passkey.add_css_class("sas-code");
        imp.passkey.set_selectable(true);
        imp.passkey.set_visible(false);
        root.append(&imp.passkey);

        imp.spinner.set_size_request(32, 32);
        imp.spinner.set_halign(gtk::Align::Center);
        imp.spinner.set_margin_top(6);
        root.append(&imp.spinner);

        imp.dots.set_orientation(gtk::Orientation::Horizontal);
        imp.dots.set_spacing(8);
        imp.dots.set_halign(gtk::Align::Center);
        imp.dots.set_margin_top(6);
        for _ in 0..STEPS {
            let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            dot.add_css_class("step-dot");
            dot.set_size_request(8, 8);
            imp.dots.append(&dot);
        }
        root.append(&imp.dots);

        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        buttons.set_halign(gtk::Align::Center);
        buttons.set_margin_top(12);
        imp.retry.set_label(&gettext("Try again"));
        imp.retry.add_css_class("pill");
        imp.retry.set_visible(false);
        let d = self.clone();
        imp.retry.connect_clicked(move |_| d.start());
        buttons.append(&imp.retry);
        imp.primary.add_css_class("pill");
        let d = self.clone();
        imp.primary.connect_clicked(move |_| {
            if d.imp().stage.get().is_none() {
                d.start();
            } else {
                d.close();
            }
        });
        buttons.append(&imp.primary);
        root.append(&buttons);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&root));
        self.set_child(Some(&toolbar));
    }

    fn show_intro(&self) {
        let imp = self.imp();
        imp.stage.set(None);
        let name = self.device().name();
        imp.icon.set_icon_name(Some("bluetooth-symbolic"));
        imp.title.set_text(&gettext("Talk through this PC"));
        // Translators: {device} is the name of a phone.
        imp.body.set_text(&gettext_f(
            "Tetheron pairs {device} with this computer over Bluetooth once. Afterwards, calls you \
             answer here play through the PC's speakers and microphone.\n\nKeep Bluetooth on and \
             the phone unlocked and nearby.",
            &[("device", &name)],
        ));
        imp.passkey.set_visible(false);
        imp.spinner.set_visible(false);
        imp.spinner.set_spinning(false);
        imp.dots.set_visible(false);
        imp.retry.set_visible(false);
        // Translators: button that starts the Bluetooth pairing.
        imp.primary.set_label(&gettext("Start"));
        imp.primary.add_css_class("suggested-action");
    }

    /// Not started yet, or the last attempt failed.
    pub fn can_start(&self) -> bool {
        matches!(self.imp().stage.get(), None | Some(BtPairingStage::Failed))
    }

    /// Call `PairBluetooth()`; progress then arrives via `BluetoothPairing`.
    pub fn start(&self) {
        self.set_stage(BtPairingStage::Discovering, "");
        let app = TetherApplication::default();
        let backend = app.backend();
        let id = self.device().id();
        let d = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.pair_bluetooth(&id).await {
                d.set_stage(BtPairingStage::Failed, &e.to_string());
            }
        });
    }

    /// Jump straight to a stage (dialog opened by a daemon-initiated flow).
    pub fn set_stage(&self, stage: BtPairingStage, detail: &str) {
        let imp = self.imp();
        imp.stage.set(Some(stage));
        imp.title.set_text(&stage.title());
        let body = match stage {
            BtPairingStage::Failed if !detail.is_empty() => {
                format!("{detail}\n\n{}", stage.description())
            }
            BtPairingStage::Pairing if !detail.is_empty() => {
                // Translators: {device} is the Bluetooth name of the phone.
                gettext_f(
                    "Pairing with {device}. Watch for a prompt on the phone.",
                    &[("device", &detail)],
                )
            }
            _ => stage.description().to_owned(),
        };
        imp.body.set_text(&body);
        let passkey = stage == BtPairingStage::Confirm && !detail.is_empty();
        imp.passkey.set_visible(passkey);
        if passkey {
            imp.passkey.set_text(&format_passkey(detail));
        }
        let running = stage.in_progress();
        imp.spinner.set_visible(running);
        imp.spinner.set_spinning(running);
        imp.icon.set_icon_name(Some(match stage {
            BtPairingStage::Done => "bluetooth-active-symbolic",
            BtPairingStage::Failed => "bluetooth-disabled-symbolic",
            _ => "bluetooth-symbolic",
        }));
        for c in ["success", "error"] {
            imp.icon.remove_css_class(c);
        }
        match stage {
            BtPairingStage::Done => imp.icon.add_css_class("success"),
            BtPairingStage::Failed => imp.icon.add_css_class("error"),
            _ => {}
        }
        imp.dots.set_visible(!matches!(
            stage,
            BtPairingStage::Done | BtPairingStage::Failed
        ));
        let step = stage.step();
        let mut i = 0;
        let mut child = imp.dots.first_child();
        while let Some(dot) = child {
            if i <= step {
                dot.add_css_class("active");
            } else {
                dot.remove_css_class("active");
            }
            i += 1;
            child = dot.next_sibling();
        }
        imp.retry.set_visible(stage == BtPairingStage::Failed);
        imp.primary.remove_css_class("suggested-action");
        imp.primary.set_label(&match stage {
            BtPairingStage::Done => gettext("Done"),
            BtPairingStage::Failed => gettext("Close"),
            // Translators: button that closes the dialog while pairing goes on.
            _ => gettext("Hide"),
        });
        if stage == BtPairingStage::Done {
            imp.primary.add_css_class("suggested-action");
        }
        imp.primary.set_tooltip_text(
            if running || stage == BtPairingStage::Confirm {
                Some(gettext("Pairing continues in the background"))
            } else {
                None
            }
            .as_deref(),
        );
    }
}

/// "482913" → "482 913" for easier comparison.
pub fn format_passkey(detail: &str) -> String {
    let digits: String = detail.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 6 {
        format!("{} {}", &digits[..3], &digits[3..])
    } else {
        detail.trim().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::format_passkey;

    #[test]
    fn passkey_grouping() {
        assert_eq!(format_passkey("482913"), "482 913");
        assert_eq!(format_passkey("0042"), "0042");
        assert_eq!(format_passkey(" 123456 "), "123 456");
    }
}
