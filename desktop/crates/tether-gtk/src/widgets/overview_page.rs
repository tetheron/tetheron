// SPDX-License-Identifier: GPL-3.0-or-later
//! Overview tab: header with battery, SIM/Wi-Fi status, pairing controls
//! (inline SAS), action buttons, the now-playing card, Bluetooth call audio,
//! the phone screen and webcam sections, phone controls (Do not disturb, Ring phone, clipboard) and the live
//! notification list.

use std::cell::{OnceCell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::pairing::{pair_view, PairView};
use crate::backend::DndFilter;
use crate::clipboard::ClipboardSync;
use crate::enhance::EnhancedStatusRow;
use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::models::DeviceObject;
use crate::util;
use crate::widgets::{BtStatusRow, MediaCard, NotificationList, WebcamGroup};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct OverviewPage {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,

        pub kind_icon: gtk::Image,
        pub name_label: gtk::Label,
        pub subtitle_label: gtk::Label,
        pub status_icon: gtk::Image,
        pub status_label: gtk::Label,
        pub battery_box: gtk::Box,
        pub battery_icon: gtk::Image,
        pub battery_label: gtk::Label,
        pub battery_bar: gtk::LevelBar,
        /// SIM signal + Wi-Fi + airplane chips.
        pub connectivity_box: gtk::FlowBox,

        pub pairing_box: gtk::Box,
        pub pairing_title: gtk::Label,
        pub pairing_body: gtk::Label,
        pub pairing_spinner: gtk::Spinner,
        pub sas_label: gtk::Label,
        pub pairing_confirm: gtk::Button,
        pub pairing_cancel: gtk::Button,

        pub pair_qr_button: gtk::Button,
        pub pair_button: gtk::Button,
        pub unpair_button: gtk::Button,
        pub connect_button: gtk::Button,
        pub disconnect_button: gtk::Button,
        pub settings_button: gtk::Button,

        pub media_card: OnceCell<MediaCard>,

        pub calls_group: adw::PreferencesGroup,
        pub missed_row: adw::ActionRow,
        pub bt_row: OnceCell<BtStatusRow>,

        pub screen_group: adw::PreferencesGroup,
        pub screen_row: OnceCell<EnhancedStatusRow>,
        pub phone_audio_row: adw::SwitchRow,
        /// Phone as webcam; manages its own visibility and content.
        pub webcam_group: OnceCell<WebcamGroup>,

        pub controls_group: adw::PreferencesGroup,
        pub dnd_row: adw::SwitchRow,
        pub dnd_mode_row: adw::ComboRow,
        pub ring_row: adw::ActionRow,
        pub ring_button: gtk::Button,
        pub clipboard_row: adw::ActionRow,
        pub clipboard_copy: gtk::Button,
        pub clipboard_send: gtk::Button,
        pub updating: std::cell::Cell<bool>,

        pub notifications_group: adw::PreferencesGroup,
        pub notifications_list: gtk::ListBox,
        /// Keeps the list grouped by app and in step with the device.
        pub notifications: OnceCell<NotificationList>,
        pub notifications_count: gtk::Label,
        pub notifications_empty: gtk::Label,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for OverviewPage {
        const NAME: &'static str = "TetherOverviewPage";
        type Type = super::OverviewPage;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for OverviewPage {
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
    impl WidgetImpl for OverviewPage {}
    impl BinImpl for OverviewPage {}
}

glib::wrapper! {
    pub struct OverviewPage(ObjectSubclass<imp::OverviewPage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl OverviewPage {
    pub fn new(device: &DeviceObject) -> Self {
        let page: Self = glib::Object::new();
        page.imp().device.set(device.clone()).expect("fresh page");
        page.bind_device(device);
        page.refresh();
        page
    }

    fn device_object(&self) -> DeviceObject {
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
        imp.status_label.set_wrap(true);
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
        imp.battery_bar.set_width_request(60);
        imp.battery_bar.add_css_class("battery-bar");
        imp.battery_bar
            .add_offset_value(gtk::LEVEL_BAR_OFFSET_LOW, 15.0);
        imp.battery_bar
            .add_offset_value(gtk::LEVEL_BAR_OFFSET_HIGH, 50.0);
        imp.battery_bar
            .add_offset_value(gtk::LEVEL_BAR_OFFSET_FULL, 100.0);
        imp.battery_box.append(&imp.battery_bar);
        header_text.append(&imp.battery_box);

        imp.connectivity_box
            .set_selection_mode(gtk::SelectionMode::None);
        imp.connectivity_box.set_column_spacing(6);
        imp.connectivity_box.set_row_spacing(6);
        imp.connectivity_box.set_max_children_per_line(8);
        imp.connectivity_box.set_homogeneous(false);
        imp.connectivity_box.set_margin_top(6);
        header_text.append(&imp.connectivity_box);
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
        imp.pairing_cancel.set_label(&gettext("Cancel"));
        imp.pairing_cancel.add_css_class("pill");
        imp.pairing_confirm.set_label(&gettext("Codes match"));
        imp.pairing_confirm.add_css_class("pill");
        imp.pairing_confirm.add_css_class("suggested-action");
        pairing_buttons.append(&imp.pairing_cancel);
        pairing_buttons.append(&imp.pairing_confirm);
        imp.pairing_box.append(&pairing_buttons);
        root.append(&imp.pairing_box);

        // --- Action buttons ----------------------------------------------------
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        actions.set_halign(gtk::Align::Start);
        // The QR code is the recommended way; the code is the alternative.
        imp.pair_qr_button.set_label(&gettext("Pair with QR Code…"));
        imp.pair_qr_button.add_css_class("pill");
        imp.pair_qr_button.add_css_class("suggested-action");
        imp.pair_qr_button.set_action_name(Some("app.pairing-qr"));
        imp.pair_qr_button.set_tooltip_text(Some(&gettext(
            "Recommended: scan a QR code with the phone, with no code to compare",
        )));
        imp.pair_button.set_label(&gettext("Pair with a Code"));
        imp.pair_button.add_css_class("pill");
        imp.unpair_button.set_label(&gettext("Unpair"));
        imp.unpair_button.add_css_class("pill");
        imp.unpair_button.add_css_class("destructive-action");
        imp.connect_button.set_label(&gettext("Connect"));
        imp.connect_button.add_css_class("pill");
        imp.connect_button.add_css_class("suggested-action");
        imp.disconnect_button.set_label(&gettext("Disconnect"));
        imp.disconnect_button.add_css_class("pill");
        imp.disconnect_button.set_tooltip_text(Some(&gettext(
            "Close the connection and stay disconnected until you press Connect (on either device)",
        )));
        imp.settings_button
            .set_label(&gettext("Notification settings…"));
        imp.settings_button.add_css_class("pill");
        imp.settings_button.set_tooltip_text(Some(&gettext(
            "Choose which apps may send notifications here",
        )));
        for b in [
            &imp.pair_qr_button,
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

        // --- Now playing -------------------------------------------------------
        let media_card = MediaCard::new();
        root.append(&media_card);
        imp.media_card.set(media_card).expect("fresh page");

        // --- Calls: Bluetooth call audio + missed calls ----------------------------
        imp.calls_group.set_title(&gettext("Calls"));
        imp.missed_row.set_title(&gettext("Missed calls"));
        imp.missed_row
            .add_prefix(&gtk::Image::from_icon_name("call-missed-symbolic"));
        imp.missed_row.set_activatable(true);
        imp.missed_row
            .add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let page = self.clone();
        imp.missed_row.connect_activated(move |_| {
            TetherApplication::default().show_calls_tab(&page.device_object(), None);
        });
        imp.calls_group.add(&imp.missed_row);
        root.append(&imp.calls_group);

        // --- Phone screen (enhanced tier) ------------------------------------------
        imp.screen_group.set_title(&gettext("Phone screen"));
        imp.screen_group.set_visible(false);
        root.append(&imp.screen_group);

        // --- Phone controls ------------------------------------------------------
        // Translators: heading of the group with controls of the phone (Do
        // not disturb, Find my phone, Clipboard sync).
        imp.controls_group.set_title(&gettext("Phone"));
        imp.dnd_row.set_title(&gettext("Do not disturb"));
        imp.dnd_row
            .set_subtitle(&gettext("Silence notifications on the phone"));
        imp.dnd_row.add_prefix(&gtk::Image::from_icon_name(
            "notifications-disabled-symbolic",
        ));
        let page = self.clone();
        imp.dnd_row.connect_active_notify(move |row| {
            if page.imp().updating.get() {
                return;
            }
            let filter = if row.is_active() {
                // Keep the phone's current mode when it is already a DND mode.
                let cur = page.device_object().dnd_filter_enum();
                if cur.is_on() {
                    cur
                } else {
                    DndFilter::Priority
                }
            } else {
                DndFilter::All
            };
            page.run(String::new(), move |b, id| {
                Box::pin(async move { b.set_dnd(&id, filter).await })
            });
        });
        imp.controls_group.add(&imp.dnd_row);

        // Translators: which kind of "Do not disturb" the phone uses.
        imp.dnd_mode_row.set_title(&gettext("Mode"));
        let modes = [
            gettext("Priority only"),
            gettext("Alarms only"),
            gettext("Total silence"),
        ];
        imp.dnd_mode_row.set_model(Some(&gtk::StringList::new(
            &modes.iter().map(String::as_str).collect::<Vec<_>>(),
        )));
        let page = self.clone();
        imp.dnd_mode_row.connect_selected_notify(move |row| {
            if page.imp().updating.get() {
                return;
            }
            let filter = match row.selected() {
                0 => DndFilter::Priority,
                1 => DndFilter::Alarms,
                _ => DndFilter::None,
            };
            page.run(String::new(), move |b, id| {
                Box::pin(async move { b.set_dnd(&id, filter).await })
            });
        });
        imp.controls_group.add(&imp.dnd_mode_row);

        imp.ring_row.set_title(&gettext("Find my phone"));
        imp.ring_row.set_subtitle(&gettext(
            "Ring at full volume, even on silent, until you stop it on the phone",
        ));
        imp.ring_row
            .add_prefix(&gtk::Image::from_icon_name("alarm-symbolic"));
        imp.ring_button.set_label(&gettext("Ring phone"));
        imp.ring_button.set_valign(gtk::Align::Center);
        imp.ring_button.add_css_class("pill");
        let page = self.clone();
        imp.ring_button.connect_clicked(move |_| {
            let start = !page.device_object().ringing();
            let success = if start {
                gettext("Ringing…")
            } else {
                String::new()
            };
            page.run(success, move |b, id| {
                Box::pin(async move { b.ring_phone(&id, start).await })
            });
        });
        imp.ring_row.add_suffix(&imp.ring_button);
        imp.controls_group.add(&imp.ring_row);

        imp.clipboard_row.set_title(&gettext("Clipboard sync"));
        imp.clipboard_row
            .add_prefix(&gtk::Image::from_icon_name("edit-copy-symbolic"));
        imp.clipboard_row.set_subtitle_lines(2);
        imp.clipboard_copy.set_icon_name("edit-copy-symbolic");
        imp.clipboard_copy.set_valign(gtk::Align::Center);
        imp.clipboard_copy.add_css_class("flat");
        imp.clipboard_copy.set_tooltip_text(Some(&gettext(
            "Copy the phone's last clipboard text to this desktop",
        )));
        let page = self.clone();
        imp.clipboard_copy.connect_clicked(move |_| {
            let app = TetherApplication::default();
            app.clipboard().copy_last(&app, &page.device_object());
        });
        imp.clipboard_send.set_icon_name("document-send-symbolic");
        imp.clipboard_send.set_valign(gtk::Align::Center);
        imp.clipboard_send.add_css_class("flat");
        imp.clipboard_send
            .set_tooltip_text(Some(&ClipboardSync::send_tooltip()));
        let page = self.clone();
        imp.clipboard_send.connect_clicked(move |_| {
            let app = TetherApplication::default();
            app.clipboard().send_now(&app, &page.device_object());
        });
        imp.clipboard_row.add_suffix(&imp.clipboard_copy);
        // Clipboard is synced automatically both ways; no manual "send" button.
        imp.controls_group.add(&imp.clipboard_row);
        root.append(&imp.controls_group);

        // --- Notifications -----------------------------------------------------
        imp.notifications_group.set_title(&gettext("Notifications"));
        imp.notifications_group.set_description(Some(&gettext(
            "Live from the phone, grouped by app. Replies and dismissals are synced back.",
        )));
        imp.notifications_count.add_css_class("dim-label");
        imp.notifications_count.add_css_class("numeric");
        imp.notifications_count.set_valign(gtk::Align::Center);
        imp.notifications_group
            .set_header_suffix(Some(&imp.notifications_count));

        imp.notifications_list.add_css_class("boxed-list");
        imp.notifications_list
            .set_selection_mode(gtk::SelectionMode::None);
        imp.notifications_empty
            .set_text(&gettext("No notifications right now"));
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
            page.run(gettext("Pairing request sent"), |b, id| {
                Box::pin(async move { b.request_pair(&id).await })
            })
        });
        let page = self.clone();
        imp.unpair_button
            .connect_clicked(move |_| page.confirm_unpair());
        let page = self.clone();
        imp.connect_button.connect_clicked(move |_| {
            page.run(gettext("Connecting…"), |b, id| {
                Box::pin(async move { b.connect_device(&id).await })
            })
        });
        let page = self.clone();
        imp.disconnect_button.connect_clicked(move |_| {
            // Translators: toast after the user pressed Disconnect.
            page.run(gettext("Disconnected"), |b, id| {
                Box::pin(async move { b.disconnect_device(&id).await })
            })
        });
        let page = self.clone();
        imp.pairing_confirm.connect_clicked(move |_| {
            page.run(String::new(), |b, id| {
                Box::pin(async move { b.confirm_pair(&id).await })
            })
        });
        let page = self.clone();
        imp.pairing_cancel.connect_clicked(move |_| {
            page.run(gettext("Pairing cancelled"), |b, id| {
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
            if let Some(list) = page.imp().notifications.get() {
                list.refresh_times();
            }
            glib::ControlFlow::Continue
        });
    }

    fn bind_device(&self, device: &DeviceObject) {
        let imp = self.imp();
        if let Some(card) = imp.media_card.get() {
            card.bind(device);
        }
        let bt_row = BtStatusRow::new(device);
        imp.calls_group.add(&bt_row);
        imp.bt_row.set(bt_row).expect("fresh page");
        let screen_row = EnhancedStatusRow::new(device);
        imp.screen_group.add(&screen_row);
        // Phone audio sits with the phone screen: both need the helper.
        imp.phone_audio_row
            .set_title(&gettext("Play phone audio on this PC"));
        imp.phone_audio_row.set_subtitle_lines(0);
        imp.phone_audio_row
            .add_prefix(&gtk::Image::from_icon_name("audio-speakers-symbolic"));
        let page = self.clone();
        imp.phone_audio_row.connect_active_notify(move |row| {
            let dev = page.device_object();
            // Programmatic updates mirror the property; only a change by the
            // user is sent.
            if row.is_active() != dev.snapshot().phone_audio {
                TetherApplication::default().set_phone_audio(&dev, row.is_active());
            }
        });
        imp.screen_group.add(&imp.phone_audio_row);
        imp.screen_row.set(screen_row).expect("fresh page");
        // The webcam needs the helper too, and has its own section below.
        let webcam = WebcamGroup::new(device);
        if let Some(root) = imp.screen_group.parent().and_downcast::<gtk::Box>() {
            root.insert_child_after(&webcam, Some(&imp.screen_group));
        }
        imp.webcam_group.set(webcam).expect("fresh page");
        let weak = self.downgrade();
        let id = device.connect_notify_local(None, move |_, _| {
            if let Some(page) = weak.upgrade() {
                page.refresh();
            }
        });
        imp.handlers.borrow_mut().push(id);
        let list = NotificationList::new(device, &imp.notifications_list);
        if imp.notifications.set(list).is_err() {
            unreachable!("fresh page");
        }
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

    fn chip(icon: &str, text: &str, tooltip: &str) -> gtk::Box {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        b.add_css_class("status-chip");
        b.set_tooltip_text(Some(tooltip));
        let i = gtk::Image::from_icon_name(icon);
        i.set_pixel_size(16);
        b.append(&i);
        if !text.is_empty() {
            let l = gtk::Label::new(Some(text));
            l.add_css_class("caption");
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
            l.set_max_width_chars(18);
            b.append(&l);
        }
        b
    }

    /// Re-render header, pairing card, buttons and controls from the device snapshot.
    pub fn refresh(&self) {
        let imp = self.imp();
        let d = self.device_object().snapshot();

        imp.kind_icon.set_icon_name(Some(d.kind.icon_name()));
        imp.name_label.set_text(&d.name);
        imp.subtitle_label.set_text(&util::device_subtitle(&d));

        let (icon, text) = if d.connected {
            ("network-transmit-receive-symbolic", gettext("Connected"))
        } else if d.paired && d.held {
            (
                "network-offline-symbolic",
                gettext("Disconnected — press Connect to resume"),
            )
        } else if d.paired && d.reachable {
            (
                "network-idle-symbolic",
                gettext("Paired · on this network, reconnecting…"),
            )
        } else if d.paired {
            ("network-offline-symbolic", gettext("Paired · offline"))
        } else if d.reachable {
            (
                "network-wireless-signal-good-symbolic",
                gettext("Available to pair"),
            )
        } else {
            ("network-offline-symbolic", gettext("Not paired · offline"))
        };
        imp.status_icon.set_icon_name(Some(icon));
        let mut status = text;
        if let Some(addr) = d.addresses.first() {
            if d.connected || (d.reachable && !d.held) {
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
                label.push_str(" · ");
                // Translators: follows the battery level, as in "80 % · Charging".
                label.push_str(&gettext("Charging"));
            }
            imp.battery_label.set_text(&label);
            imp.battery_bar.set_value(f64::from(d.battery_level));
        }

        // Connectivity chips.
        while let Some(child) = imp.connectivity_box.first_child() {
            imp.connectivity_box.remove(&child);
        }
        let show_conn = d.connected && d.has_capability("connectivity");
        imp.connectivity_box.set_visible(show_conn);
        if show_conn {
            if d.airplane_mode {
                imp.connectivity_box.append(&Self::chip(
                    "airplane-mode-symbolic",
                    &gettext("Airplane mode"),
                    &gettext("Airplane mode is on"),
                ));
            }
            for sim in &d.sims {
                let mut text = sim.carrier.clone();
                if !sim.network_type.is_empty() {
                    text.push_str(&format!(" {}", sim.network_type));
                }
                let tip = match (sim.network_type.is_empty(), sim.data_active) {
                    // Translators: tooltip of a SIM card. {id} is its number,
                    // {carrier} the network operator, {network} the kind of
                    // network such as "LTE" or "5G", {level} the signal
                    // strength from 0 to 4.
                    (false, false) => gettext_f(
                        "SIM {id}: {carrier} ({network}), signal {level}/4",
                        &[
                            ("id", &sim.sub_id),
                            ("carrier", &sim.carrier),
                            ("network", &sim.network_type),
                            ("level", &sim.level),
                        ],
                    ),
                    // Translators: tooltip of a SIM card. {id} is its number,
                    // {carrier} the network operator, {network} the kind of
                    // network such as "LTE" or "5G", {level} the signal
                    // strength from 0 to 4.
                    (false, true) => gettext_f(
                        "SIM {id}: {carrier} ({network}), signal {level}/4, mobile data",
                        &[
                            ("id", &sim.sub_id),
                            ("carrier", &sim.carrier),
                            ("network", &sim.network_type),
                            ("level", &sim.level),
                        ],
                    ),
                    // Translators: tooltip of a SIM card. {id} is its number,
                    // {carrier} the network operator, {level} the signal
                    // strength from 0 to 4.
                    (true, false) => gettext_f(
                        "SIM {id}: {carrier} (unknown network), signal {level}/4",
                        &[
                            ("id", &sim.sub_id),
                            ("carrier", &sim.carrier),
                            ("level", &sim.level),
                        ],
                    ),
                    // Translators: tooltip of a SIM card. {id} is its number,
                    // {carrier} the network operator, {level} the signal
                    // strength from 0 to 4.
                    (true, true) => gettext_f(
                        "SIM {id}: {carrier} (unknown network), signal {level}/4, mobile data",
                        &[
                            ("id", &sim.sub_id),
                            ("carrier", &sim.carrier),
                            ("level", &sim.level),
                        ],
                    ),
                };
                let chip = Self::chip(util::cellular_icon_name(sim.level), &text, &tip);
                if sim.data_active {
                    chip.add_css_class("accent");
                }
                imp.connectivity_box.append(&chip);
            }
            if !d.wifi_ssid.is_empty() || d.wifi_level >= 0 {
                let tip = if d.wifi_ssid.is_empty() {
                    gettext("Wi-Fi")
                } else {
                    // Translators: {name} is the name of the Wi-Fi network
                    // the phone uses.
                    gettext_f("Wi-Fi: {name}", &[("name", &d.wifi_ssid)])
                };
                imp.connectivity_box.append(&Self::chip(
                    util::wifi_icon_name(d.wifi_level),
                    &d.wifi_ssid,
                    &tip,
                ));
            }
        }

        // Pairing card. The code is shown only once the daemon has it: with
        // a request from the phone it arrives a moment after the request
        // (ADR-0020), and until then the card waits.
        let view = pair_view(d.pair_state, &d.pairing_sas);
        let in_progress = view != PairView::Idle;
        imp.pairing_box.set_visible(in_progress);
        imp.pairing_spinner.set_visible(matches!(
            view,
            PairView::WaitingForPeer | PairView::WaitingForCode
        ));
        imp.sas_label.set_visible(view.sas().is_some());
        imp.pairing_confirm.set_visible(view.sas().is_some());
        match &view {
            PairView::Idle => {}
            PairView::WaitingForPeer => {
                // Translators: {device} is the name of a phone.
                imp.pairing_title
                    .set_text(&gettext_f("Waiting for {device}…", &[("device", &d.name)]));
                imp.pairing_body.set_text(&gettext(
                    "Accept the pairing request on the phone. A six-digit code then appears on both screens.",
                ));
                imp.pairing_cancel.set_label(&gettext("Cancel"));
            }
            PairView::WaitingForCode => {
                // Translators: {device} is the name of a phone.
                imp.pairing_title
                    .set_text(&gettext_f("{device} wants to pair", &[("device", &d.name)]));
                imp.pairing_body.set_text(&gettext(
                    "Waiting for the code. The six digits appear here in a moment.",
                ));
                imp.pairing_cancel.set_label(&gettext("Reject"));
            }
            PairView::Compare {
                sas,
                requested_by_peer,
            } => {
                imp.pairing_title.set_text(&if *requested_by_peer {
                    // Translators: {device} is the name of a phone.
                    gettext_f("{device} wants to pair", &[("device", &d.name)])
                } else {
                    gettext("Compare the pairing code")
                });
                // Translators: {device} is the name of a phone. "Codes
                // match" and "Reject" are the buttons below this text.
                imp.pairing_body.set_text(&gettext_f(
                    "Compare these six digits with the code on {device}. If they are the same, choose Codes match on both devices. If they differ, choose Reject.",
                    &[("device", &d.name)],
                ));
                imp.sas_label.set_text(sas);
                imp.pairing_cancel.set_label(&gettext("Reject"));
            }
        }

        // Buttons.
        imp.pair_qr_button.set_visible(!d.paired && !in_progress);
        imp.pair_button.set_visible(!d.paired && !in_progress);
        imp.pair_button
            .set_sensitive(d.reachable || !d.addresses.is_empty());
        imp.pair_button.set_tooltip_text(Some(&if d.reachable {
            gettext("Both devices show six digits, and you check that they are the same")
        } else {
            gettext("The device is not reachable right now")
        }));
        imp.unpair_button.set_visible(d.paired);
        imp.connect_button.set_visible(d.paired && !d.connected);
        imp.disconnect_button.set_visible(d.connected);
        imp.settings_button.set_visible(d.paired);

        // Calls (capability gated): the Bluetooth row manages itself; the
        // missed-calls row only appears when there are unseen ones.
        let caps = crate::backend::CallCaps::of(&d);
        imp.calls_group
            .set_visible(caps.bluetooth || (caps.calls && d.missed_calls > 0));
        if let Some(row) = imp.bt_row.get() {
            row.set_visible(caps.bluetooth);
        }
        imp.missed_row.set_visible(caps.calls && d.missed_calls > 0);

        // Phone screen: hidden for desktops, unpaired devices and daemons
        // without the enhanced tier; the row explains every other state.
        let adb_state = TetherApplication::default()
            .daemon_info()
            .map(|i| i.adb_state)
            .unwrap_or_default();
        imp.screen_group
            .set_visible(crate::backend::enhance::enhanced_section_visible(
                &d, adb_state,
            ));
        if let Some(row) = imp.screen_row.get() {
            row.refresh();
        }
        imp.phone_audio_row
            .set_visible(crate::backend::apps::phone_audio_visible(&d));
        imp.phone_audio_row.set_sensitive(d.connected);
        imp.phone_audio_row.set_subtitle(&glib::markup_escape_text(
            &crate::backend::apps::phone_audio_text(&d),
        ));
        if imp.phone_audio_row.is_active() != d.phone_audio {
            imp.phone_audio_row.set_active(d.phone_audio);
        }
        if let Some(group) = imp.webcam_group.get() {
            group.refresh();
        }
        // Translators: {n} is the number of missed calls the user has not
        // looked at yet.
        imp.missed_row.set_subtitle(&ngettext_f(
            "{n} unseen — open the Calls tab",
            "{n} unseen — open the Calls tab",
            d.missed_calls,
            &[("n", &d.missed_calls)],
        ));

        // Phone controls (capability gated).
        imp.updating.set(true);
        let dnd = d.connected && d.has_capability("dnd");
        let ring = d.connected && d.has_capability("ring");
        let clip = d.paired && d.has_capability("clipboard");
        imp.controls_group.set_visible(dnd || ring || clip);
        imp.dnd_row.set_visible(dnd);
        imp.dnd_mode_row.set_visible(dnd && d.dnd_filter.is_on());
        if dnd {
            imp.dnd_row.set_active(d.dnd_filter.is_on());
            imp.dnd_row.set_sensitive(d.dnd_can_change);
            imp.dnd_mode_row.set_sensitive(d.dnd_can_change);
            imp.dnd_row.set_subtitle(&if d.dnd_can_change {
                if d.dnd_filter.is_on() {
                    d.dnd_filter.label()
                } else {
                    gettext("Silence notifications on the phone")
                }
            } else {
                gettext("Grant Tetheron notification-policy access on the phone to change this")
            });
            imp.dnd_mode_row.set_selected(match d.dnd_filter {
                DndFilter::Alarms => 1,
                DndFilter::None => 2,
                _ => 0,
            });
        }
        imp.ring_row.set_visible(ring);
        if ring {
            imp.ring_button.set_label(&if d.ringing {
                gettext("Stop ringing")
            } else {
                gettext("Ring phone")
            });
            if d.ringing {
                imp.ring_button.add_css_class("destructive-action");
                imp.ring_button.remove_css_class("suggested-action");
            } else {
                imp.ring_button.remove_css_class("destructive-action");
            }
        }
        imp.clipboard_row.set_visible(clip);
        if clip {
            imp.clipboard_row
                .set_subtitle(&if d.last_clipboard.is_empty() {
                    gettext("Synced automatically in both directions. Last text from the phone appears here.")
                } else {
                    glib::markup_escape_text(&crate::clipboard::preview(&d.last_clipboard)).to_string()
                });
            imp.clipboard_copy
                .set_sensitive(!d.last_clipboard.is_empty());
            imp.clipboard_send.set_sensitive(d.connected);
        }
        imp.updating.set(false);
    }

    /// Run a backend call for this device, toasting `success` (if non-empty) or the error.
    fn run<F>(&self, success: String, f: F)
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
                        page.toast(&success);
                    }
                }
                Err(e) => {
                    page.toast(&format!("{e}"));
                    page.refresh();
                }
            }
        });
    }

    fn confirm_unpair(&self) {
        let d = self.device_object().snapshot();
        let dialog = adw::AlertDialog::builder()
            // Translators: {device} is the name of a phone.
            .heading(gettext_f("Unpair {device}?", &[("device", &d.name)]))
            .body(gettext(
                "The phone will forget this computer too. You can pair again at any time.",
            ))
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_response("cancel", &gettext("Cancel"));
        dialog.add_response("unpair", &gettext("Unpair"));
        dialog.set_response_appearance("unpair", adw::ResponseAppearance::Destructive);
        let page = self.clone();
        dialog.connect_response(Some("unpair"), move |_, _| {
            page.run(gettext("Unpaired"), |b, id| {
                Box::pin(async move { b.unpair(&id).await })
            });
        });
        dialog.present(Some(self));
    }

    fn toast(&self, text: &str) {
        TetherApplication::default().toast(text);
    }

    /// Focus the reply entry of the notification `key`. Returns false if not found.
    pub fn focus_reply(&self, key: &str) -> bool {
        self.imp()
            .notifications
            .get()
            .is_some_and(|list| list.focus_reply(key))
    }
}
