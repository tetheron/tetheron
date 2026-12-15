// SPDX-License-Identifier: GPL-3.0-or-later
//! `BtStatusRow`: the Bluetooth call-audio status (`BtState`) as an
//! `AdwActionRow` with the action that fits the state: *Set up call audio*
//! (`PairBluetooth` + pairing dialog), *Connect* / *Disconnect*. Used on the
//! Calls tab and the Overview.

use std::cell::{OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::BtState;
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct BtStatusRow {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub icon: gtk::Image,
        pub setup: gtk::Button,
        pub connect: gtk::Button,
        pub disconnect: gtk::Button,
        pub spinner: gtk::Spinner,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BtStatusRow {
        const NAME: &'static str = "TetherBtStatusRow";
        type Type = super::BtStatusRow;
        type ParentType = adw::ActionRow;
    }

    impl ObjectImpl for BtStatusRow {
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
    impl WidgetImpl for BtStatusRow {}
    impl ListBoxRowImpl for BtStatusRow {}
    impl PreferencesRowImpl for BtStatusRow {}
    impl ActionRowImpl for BtStatusRow {}
}

glib::wrapper! {
    pub struct BtStatusRow(ObjectSubclass<imp::BtStatusRow>)
        @extends adw::ActionRow, adw::PreferencesRow, gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl BtStatusRow {
    pub fn new(device: &DeviceObject) -> Self {
        let row: Self = glib::Object::new();
        row.imp().device.set(device.clone()).expect("fresh row");
        let weak = row.downgrade();
        let id = device.connect_notify_local(None, move |_, pspec| {
            if matches!(
                pspec.name(),
                "bt-state" | "connected" | "bt-address" | "call-audio"
            ) {
                if let Some(r) = weak.upgrade() {
                    r.refresh();
                }
            }
        });
        row.imp().handlers.borrow_mut().push(id);
        row.refresh();
        row
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.add_css_class("bt-status-row");
        // No line limit: the explanations must stay readable in narrow layouts.
        self.set_subtitle_lines(0);
        imp.icon.set_pixel_size(24);
        imp.icon.add_css_class("bt-status-icon");
        self.add_prefix(&imp.icon);

        imp.spinner.set_visible(false);
        imp.spinner.set_valign(gtk::Align::Center);
        self.add_suffix(&imp.spinner);

        imp.setup.set_label(&gettext("Set Up"));
        imp.setup.add_css_class("pill");
        imp.setup.add_css_class("suggested-action");
        imp.setup.add_css_class("small-pill");
        imp.setup.set_valign(gtk::Align::Center);
        imp.setup.set_tooltip_text(Some(&gettext(
            "Pair the phone with this PC over Bluetooth so calls can play here",
        )));
        let row = self.clone();
        imp.setup.connect_clicked(move |_| {
            TetherApplication::default().start_bluetooth_pairing(&row.device());
        });
        self.add_suffix(&imp.setup);

        imp.connect.set_label(&gettext("Connect"));
        imp.connect.add_css_class("pill");
        imp.connect.add_css_class("small-pill");
        imp.connect.set_valign(gtk::Align::Center);
        imp.connect
            .set_tooltip_text(Some(&gettext("Connect the hands-free link to this PC")));
        let row = self.clone();
        imp.connect.connect_clicked(move |_| row.run(true));
        self.add_suffix(&imp.connect);

        imp.disconnect.set_label(&gettext("Disconnect"));
        imp.disconnect.add_css_class("pill");
        imp.disconnect.add_css_class("small-pill");
        imp.disconnect.set_valign(gtk::Align::Center);
        imp.disconnect.set_tooltip_text(Some(&gettext(
            "Stop using this PC as the phone's hands-free device (calls stay on the phone)",
        )));
        let row = self.clone();
        imp.disconnect.connect_clicked(move |_| row.run(false));
        self.add_suffix(&imp.disconnect);
    }

    fn run(&self, connect: bool) {
        let imp = self.imp();
        imp.spinner.set_visible(true);
        imp.spinner.set_spinning(true);
        imp.connect.set_sensitive(false);
        imp.disconnect.set_sensitive(false);
        let app = TetherApplication::default();
        let backend = app.backend();
        let id = self.device().id();
        let row = self.clone();
        glib::spawn_future_local(async move {
            let res = if connect {
                backend.connect_bluetooth(&id).await
            } else {
                backend.disconnect_bluetooth(&id).await
            };
            let imp = row.imp();
            imp.spinner.set_spinning(false);
            imp.spinner.set_visible(false);
            imp.connect.set_sensitive(true);
            imp.disconnect.set_sensitive(true);
            if let Err(e) = res {
                app.toast(&if connect {
                    gettext_f("Could not connect Bluetooth: {error}", &[("error", &e)])
                } else {
                    gettext_f("Could not disconnect Bluetooth: {error}", &[("error", &e)])
                });
            }
            row.refresh();
        });
    }

    fn refresh(&self) {
        let imp = self.imp();
        let d = self.device().snapshot();
        let state = d.bt_state;
        imp.icon.set_icon_name(Some(state.icon_name()));
        for c in ["success", "warning", "dim-label"] {
            imp.icon.remove_css_class(c);
        }
        imp.icon.add_css_class(match state {
            BtState::Connected => "success",
            BtState::Off | BtState::Paired => "warning",
            _ => "dim-label",
        });
        self.set_title(&state.title());
        let mut subtitle = state.description().to_owned();
        if state == BtState::Connected && !d.bt_address.is_empty() {
            subtitle = format!("{subtitle} ({})", d.bt_address);
        }
        self.set_subtitle(&glib::markup_escape_text(&subtitle));
        let online = d.connected;
        imp.setup
            .set_visible(matches!(state, BtState::Unpaired | BtState::Off));
        imp.setup.set_sensitive(online);
        imp.setup.set_tooltip_text(Some(&if state == BtState::Off {
            gettext("Turn on Bluetooth and pair the phone with this PC so calls can play here")
        } else {
            gettext("Pair the phone with this PC over Bluetooth so calls can play here")
        }));
        imp.connect.set_visible(state == BtState::Paired);
        imp.disconnect.set_visible(state == BtState::Connected);
    }
}
