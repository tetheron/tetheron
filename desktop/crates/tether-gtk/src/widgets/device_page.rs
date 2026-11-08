// SPDX-License-Identifier: GPL-3.0-or-later
//! Content page for one device: header with battery and connection state,
//! pairing controls (inline SAS), and the live notification list.

use std::cell::OnceCell;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::PairState;
use crate::models::{DeviceObject, NotificationObject};
use crate::util;
use crate::widgets::NotificationRow;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct DevicePage {
        pub device: OnceCell<DeviceObject>,

        pub kind_icon: gtk::Image,
        pub name_label: gtk::Label,
        pub subtitle_label: gtk::Label,
        pub status_icon: gtk::Image,
        pub status_label: gtk::Label,
        pub battery_box: gtk::Box,
        pub battery_icon: gtk::Image,
        pub battery_label: gtk::Label,
        pub battery_bar: gtk::LevelBar,

        pub pairing_box: gtk::Box,
        pub pairing_title: gtk::Label,
        pub pairing_body: gtk::Label,
        pub pairing_spinner: gtk::Spinner,
        pub sas_label: gtk::Label,
        pub pairing_confirm: gtk::Button,
        pub pairing_cancel: gtk::Button,

        pub pair_button: gtk::Button,
        pub unpair_button: gtk::Button,
        pub connect_button: gtk::Button,
        pub disconnect_button: gtk::Button,
        pub settings_button: gtk::Button,

        pub notifications_group: adw::PreferencesGroup,
        pub notifications_list: gtk::ListBox,
        pub notifications_count: gtk::Label,
        pub notifications_empty: gtk::Label,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DevicePage {
        const NAME: &'static str = "TetherDevicePage";
        type Type = super::DevicePage;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for DevicePage {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }
    }
    impl WidgetImpl for DevicePage {}
    impl BinImpl for DevicePage {}
}

glib::wrapper! {
    pub struct DevicePage(ObjectSubclass<imp::DevicePage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl DevicePage {
    pub fn new(device: &DeviceObject) -> Self {
        let page: Self = glib::Object::new();
        page.imp().device.set(device.clone()).expect("fresh page");
        page.bind_device(device);
        page.refresh();
        page
    }

    /// The device object this page is bound to.
    pub fn device_object(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 24);
        root.set_margin_top(24);
        root.set_margin_bottom(32);
        root.set_margin_start(16);
        root.set_margin_end(16);

        // --- Header ----------------------------------------------------------
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 18);
        imp.kind_icon.set_pixel_size(64);
        imp.kind_icon.set_valign(gtk::Align::Start);
        imp.kind_icon.add_css_class("device-icon");
        header.append(&imp.kind_icon);

        let header_text = gtk::Box::new(gtk::Orientation::Vertical, 4);
        header_text.set_hexpand(true);
        header_text.set_valign(gtk::Align::Center);
        imp.name_label.add_css_class("title-1");
        imp.name_label.set_xalign(0.0);
        imp.name_label.set_wrap(true);
        imp.name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.name_label.set_lines(2);
        header_text.append(&imp.name_label);
        imp.subtitle_label.add_css_class("dim-label");
        imp.subtitle_label.set_xalign(0.0);
        imp.subtitle_label.set_wrap(true);
        header_text.append(&imp.subtitle_label);

        let status_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        status_row.set_margin_top(4);
        imp.status_icon.set_pixel_size(16);
        status_row.append(&imp.status_icon);
        imp.status_label.set_xalign(0.0);
        status_row.append(&imp.status_label);
        header_text.append(&status_row);

        imp.battery_box
            .set_orientation(gtk::Orientation::Horizontal);
        imp.battery_box.set_spacing(8);
        imp.battery_icon.set_pixel_size(16);
        imp.battery_box.append(&imp.battery_icon);
        imp.battery_label.add_css_class("numeric");
        imp.battery_box.append(&imp.battery_label);
        imp.battery_bar.set_min_value(0.0);
        imp.battery_bar.set_max_value(100.0);
        imp.battery_bar.set_hexpand(true);
        imp.battery_bar.set_valign(gtk::Align::Center);
        imp.battery_bar.set_width_request(120);
        imp.battery_bar.add_css_class("battery-bar");
        imp.battery_bar
            .add_offset_value(gtk::LEVEL_BAR_OFFSET_LOW, 15.0);
        imp.battery_bar
            .add_offset_value(gtk::LEVEL_BAR_OFFSET_HIGH, 50.0);
        imp.battery_bar
            .add_offset_value(gtk::LEVEL_BAR_OFFSET_FULL, 100.0);
        imp.battery_box.append(&imp.battery_bar);
        header_text.append(&imp.battery_box);
        header.append(&header_text);
        root.append(&header);

        // --- Pairing in progress ---------------------------------------------
        imp.pairing_box.set_orientation(gtk::Orientation::Vertical);
        imp.pairing_box.set_spacing(12);
        imp.pairing_box.add_css_class("card");
        imp.pairing_box.add_css_class("pairing-card");
        let pairing_head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        imp.pairing_spinner.set_spinning(true);
        pairing_head.append(&imp.pairing_spinner);
        imp.pairing_title.add_css_class("heading");
        imp.pairing_title.set_xalign(0.0);
        imp.pairing_title.set_hexpand(true);
        pairing_head.append(&imp.pairing_title);
        imp.pairing_box.append(&pairing_head);
        imp.pairing_body.set_xalign(0.0);
        imp.pairing_body.set_wrap(true);
        imp.pairing_body.add_css_class("dim-label");
        imp.pairing_box.append(&imp.pairing_body);
        imp.sas_label.add_css_class("sas-code");
        imp.sas_label.set_selectable(true);
        imp.sas_label.set_halign(gtk::Align::Center);
        imp.pairing_box.append(&imp.sas_label);
        let pairing_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        pairing_buttons.set_halign(gtk::Align::End);
        imp.pairing_cancel.set_label("Cancel");
        imp.pairing_cancel.add_css_class("pill");
        imp.pairing_confirm.set_label("Codes match");
        imp.pairing_confirm.add_css_class("pill");
        imp.pairing_confirm.add_css_class("suggested-action");
        pairing_buttons.append(&imp.pairing_cancel);
        pairing_buttons.append(&imp.pairing_confirm);
        imp.pairing_box.append(&pairing_buttons);
        root.append(&imp.pairing_box);

        // --- Action buttons ----------------------------------------------------
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.set_halign(gtk::Align::Start);
        imp.pair_button.set_label("Pair");
        imp.pair_button.add_css_class("pill");
        imp.pair_button.add_css_class("suggested-action");
        imp.unpair_button.set_label("Unpair");
        imp.unpair_button.add_css_class("pill");
        imp.unpair_button.add_css_class("destructive-action");
        imp.connect_button.set_label("Connect");
        imp.connect_button.add_css_class("pill");
        imp.connect_button.add_css_class("suggested-action");
        imp.disconnect_button.set_label("Disconnect");
        imp.disconnect_button.add_css_class("pill");
        imp.settings_button.set_label("Notification settings…");
        imp.settings_button.add_css_class("pill");
        imp.settings_button
            .set_tooltip_text(Some("Choose which apps may send notifications here"));
        for b in [
            &imp.pair_button,
            &imp.connect_button,
            &imp.disconnect_button,
            &imp.unpair_button,
            &imp.settings_button,
        ] {
            actions.append(b);
        }
        let actions_scroller = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .child(&actions)
            .build();
        root.append(&actions_scroller);

        // --- Notifications -----------------------------------------------------
        imp.notifications_group.set_title("Notifications");
        imp.notifications_group.set_description(Some(
            "Live from the phone. Replies and dismissals are synced back.",
        ));
        imp.notifications_count.add_css_class("dim-label");
        imp.notifications_count.add_css_class("numeric");
        imp.notifications_count.set_valign(gtk::Align::Center);
        imp.notifications_group
            .set_header_suffix(Some(&imp.notifications_count));

        imp.notifications_list.add_css_class("boxed-list");
        imp.notifications_list
            .set_selection_mode(gtk::SelectionMode::None);
        imp.notifications_empty
            .set_text("No notifications right now");
        imp.notifications_empty.add_css_class("dim-label");
        imp.notifications_empty.set_margin_top(18);
        imp.notifications_empty.set_margin_bottom(18);
        imp.notifications_list
            .set_placeholder(Some(&imp.notifications_empty));
        imp.notifications_group.add(&imp.notifications_list);
        root.append(&imp.notifications_group);

        let clamp = adw::Clamp::builder()
            .maximum_size(760)
            .tightening_threshold(560)
            .child(&root)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .build();
        self.set_child(Some(&scroller));

        // --- Button handlers ---------------------------------------------------
        let page = self.clone();
        imp.pair_button.connect_clicked(move |_| {
            page.run("Pairing request sent", |b, id| {
                Box::pin(async move { b.request_pair(&id).await })
            })
        });
        let page = self.clone();
        imp.unpair_button
            .connect_clicked(move |_| page.confirm_unpair());
        let page = self.clone();
        imp.connect_button.connect_clicked(move |_| {
            page.run("Connecting…", |b, id| {
                Box::pin(async move { b.connect_device(&id).await })
            })
        });
        let page = self.clone();
        imp.disconnect_button.connect_clicked(move |_| {
            page.run("Disconnected", |b, id| {
                Box::pin(async move { b.disconnect_device(&id).await })
            })
        });
        let page = self.clone();
        imp.pairing_confirm.connect_clicked(move |_| {
            page.run("", |b, id| {
                Box::pin(async move { b.confirm_pair(&id).await })
            })
        });
        let page = self.clone();
        imp.pairing_cancel.connect_clicked(move |_| {
            page.run("Pairing cancelled", |b, id| {
                Box::pin(async move { b.reject_pair(&id).await })
            })
        });
        let page = self.clone();
        imp.settings_button.connect_clicked(move |_| {
            let id = page.device_object().id();
            if let Some(app) = gtk::gio::Application::default() {
                app.activate_action("app-notification-settings", Some(&id.to_variant()));
            }
        });

        // Refresh relative timestamps every 30 s while the page exists.
        let weak = self.downgrade();
        glib::timeout_add_local(Duration::from_secs(30), move || {
            let Some(page) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let list = &page.imp().notifications_list;
            let mut i = 0;
            while let Some(row) = list.row_at_index(i) {
                if let Some(r) = row.downcast_ref::<NotificationRow>() {
                    r.refresh_time();
                }
                i += 1;
            }
            glib::ControlFlow::Continue
        });
    }

    fn bind_device(&self, device: &DeviceObject) {
        let imp = self.imp();
        let weak = self.downgrade();
        device.connect_notify_local(None, move |_, _| {
            if let Some(page) = weak.upgrade() {
                page.refresh();
            }
        });
        let id = device.id();
        imp.notifications_list
            .bind_model(Some(device.notifications()), move |item| {
                let n = item
                    .downcast_ref::<NotificationObject>()
                    .expect("notification store holds NotificationObject");
                NotificationRow::new(&id, n).upcast()
            });
        let weak = self.downgrade();
        device
            .notifications()
            .connect_items_changed(move |store, _, _, _| {
                if let Some(page) = weak.upgrade() {
                    page.update_count(store.n_items());
                }
            });
        self.update_count(device.notifications().n_items());
    }

    fn update_count(&self, n: u32) {
        let imp = self.imp();
        imp.notifications_count
            .set_text(&if n == 0 { String::new() } else { n.to_string() });
    }

    /// Re-render header, pairing card and buttons from the device snapshot.
    pub fn refresh(&self) {
        let imp = self.imp();
        let d = self.device_object().snapshot();

        imp.kind_icon.set_icon_name(Some(d.kind.icon_name()));
        imp.name_label.set_text(&d.name);
        imp.subtitle_label.set_text(&util::device_subtitle(&d));

        let (icon, text) = if d.connected {
            ("network-transmit-receive-symbolic", "Connected".to_owned())
        } else if d.paired && d.reachable {
            (
                "network-idle-symbolic",
                "Paired · on this network, not connected".to_owned(),
            )
        } else if d.paired {
            ("network-offline-symbolic", "Paired · offline".to_owned())
        } else if d.reachable {
            (
                "network-wireless-signal-good-symbolic",
                "Available to pair".to_owned(),
            )
        } else {
            (
                "network-offline-symbolic",
                "Not paired · offline".to_owned(),
            )
        };
        imp.status_icon.set_icon_name(Some(icon));
        let mut status = text;
        if let Some(addr) = d.addresses.first() {
            if d.connected || d.reachable {
                status.push_str(&format!(" · {addr}"));
            }
        }
        imp.status_label.set_text(&status);

        let has_battery = (0..=100).contains(&d.battery_level);
        imp.battery_box.set_visible(has_battery);
        if has_battery {
            imp.battery_icon.set_icon_name(Some(util::battery_icon_name(
                d.battery_level,
                d.battery_charging,
            )));
            let mut label = util::battery_percent(d.battery_level);
            if d.battery_charging {
                label.push_str(" · Charging");
            }
            imp.battery_label.set_text(&label);
            imp.battery_bar.set_value(f64::from(d.battery_level));
        }

        // Pairing card.
        let in_progress = d.pair_state.in_progress();
        imp.pairing_box.set_visible(in_progress);
        if in_progress {
            match d.pair_state {
                PairState::RequestedByUs => {
                    imp.pairing_spinner.set_visible(true);
                    imp.pairing_title
                        .set_text(&format!("Waiting for {}…", d.name));
                    imp.pairing_body.set_text(
                        "Accept the pairing request on the phone. A 6-digit code will appear on both screens.",
                    );
                    imp.sas_label.set_visible(false);
                    imp.pairing_confirm.set_visible(false);
                    imp.pairing_cancel.set_label("Cancel");
                }
                PairState::Confirming | PairState::RequestedByPeer => {
                    imp.pairing_spinner.set_visible(d.pairing_sas.is_empty());
                    imp.pairing_title
                        .set_text(if d.pair_state == PairState::RequestedByPeer {
                            "This device wants to pair"
                        } else {
                            "Confirm the pairing code"
                        });
                    imp.pairing_body.set_text(&format!(
                        "Confirm that this code matches the one shown on {}. Reject if it does not.",
                        d.name
                    ));
                    imp.sas_label.set_text(&d.pairing_sas);
                    imp.sas_label.set_visible(!d.pairing_sas.is_empty());
                    imp.pairing_confirm.set_visible(!d.pairing_sas.is_empty());
                    imp.pairing_cancel.set_label("Reject");
                }
                _ => {}
            }
        }

        // Buttons.
        imp.pair_button.set_visible(!d.paired && !in_progress);
        imp.pair_button
            .set_sensitive(d.reachable || !d.addresses.is_empty());
        imp.pair_button.set_tooltip_text(Some(if d.reachable {
            "Pair with this device"
        } else {
            "The device is not reachable right now"
        }));
        imp.unpair_button.set_visible(d.paired);
        imp.connect_button.set_visible(d.paired && !d.connected);
        imp.disconnect_button.set_visible(d.connected);
        imp.settings_button.set_visible(d.paired);
    }

    /// Run a backend call for this device, toasting `success` (if non-empty) or the error.
    fn run<F>(&self, success: &'static str, f: F)
    where
        F: FnOnce(
                std::sync::Arc<dyn crate::backend::Backend>,
                String,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = crate::backend::Result<()>>>,
            > + 'static,
    {
        let backend = TetherApplication::default().backend();
        let id = self.device_object().id();
        let page = self.clone();
        glib::spawn_future_local(async move {
            match f(backend, id).await {
                Ok(()) => {
                    if !success.is_empty() {
                        page.toast(success);
                    }
                }
                Err(e) => page.toast(&format!("{e}")),
            }
        });
    }

    fn confirm_unpair(&self) {
        let d = self.device_object().snapshot();
        let dialog = adw::AlertDialog::builder()
            .heading(format!("Unpair {}?", d.name))
            .body("The phone will forget this computer too. You can pair again at any time.")
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("unpair", "Unpair");
        dialog.set_response_appearance("unpair", adw::ResponseAppearance::Destructive);
        let page = self.clone();
        dialog.connect_response(Some("unpair"), move |_, _| {
            page.run("Unpaired", |b, id| {
                Box::pin(async move { b.unpair(&id).await })
            });
        });
        dialog.present(Some(self));
    }

    fn toast(&self, text: &str) {
        if let Some(win) = self.root().and_downcast::<crate::window::TetherWindow>() {
            win.toast(text);
        }
    }

    /// Focus the reply entry of the notification `key`. Returns false if not found.
    pub fn focus_reply(&self, key: &str) -> bool {
        let list = &self.imp().notifications_list;
        let mut i = 0;
        while let Some(row) = list.row_at_index(i) {
            if let Some(r) = row.downcast_ref::<NotificationRow>() {
                if r.key() == key {
                    r.grab_focus();
                    return r.focus_reply();
                }
            }
            i += 1;
        }
        false
    }
}
