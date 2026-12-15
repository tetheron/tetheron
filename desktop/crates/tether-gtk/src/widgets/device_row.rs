// SPDX-License-Identifier: GPL-3.0-or-later
//! Sidebar row for a device: kind icon, name, status line, unread-message
//! badge, battery glyph. Files dropped on the row are sent to the device.

use adw::prelude::*;
use gtk::gdk;

use crate::application::TetherApplication;
use crate::i18n::ngettext_f;
use crate::models::DeviceObject;

pub struct DeviceRow;

impl DeviceRow {
    /// Build an `AdwActionRow` bound to the device's properties.
    pub fn build(dev: &DeviceObject) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .activatable(true)
            .selectable(true)
            .subtitle_lines(1)
            .build();

        let icon = gtk::Image::builder().pixel_size(24).build();
        dev.bind_property("icon-name", &icon, "icon-name")
            .sync_create()
            .build();
        row.add_prefix(&icon);

        dev.bind_property("name", &row, "title")
            .sync_create()
            .build();
        dev.bind_property("status-line", &row, "subtitle")
            .sync_create()
            .build();

        // Unread messages badge.
        let badge = gtk::Label::new(None);
        badge.add_css_class("unread-badge");
        badge.set_valign(gtk::Align::Center);
        let update_badge = {
            let badge = badge.downgrade();
            move |dev: &DeviceObject| {
                if let Some(b) = badge.upgrade() {
                    let n = dev.unread_messages();
                    b.set_visible(n > 0);
                    b.set_text(&if n > 99 {
                        "99+".to_owned()
                    } else {
                        n.to_string()
                    });
                    b.set_tooltip_text(Some(&ngettext_f(
                        "{n} unread message",
                        "{n} unread messages",
                        n,
                        &[("n", &n)],
                    )));
                }
            }
        };
        update_badge(dev);
        dev.connect_unread_messages_notify(update_badge);
        row.add_suffix(&badge);

        let battery = gtk::Image::builder().pixel_size(16).build();
        battery.add_css_class("dim-label");
        dev.bind_property("battery-icon-name", &battery, "icon-name")
            .sync_create()
            .build();
        let update_visible = {
            let battery = battery.downgrade();
            move |dev: &DeviceObject| {
                if let Some(b) = battery.upgrade() {
                    b.set_visible(dev.connected() && dev.battery_level() >= 0);
                }
            }
        };
        update_visible(dev);
        let f = update_visible.clone();
        dev.connect_connected_notify(move |dev| f(dev));
        dev.connect_battery_level_notify(move |dev| update_visible(dev));
        row.add_suffix(&battery);

        row.set_tooltip_text(Some(&crate::util::short_id(&dev.id())));

        // Drop files on the row → SendFiles.
        let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let d = dev.clone();
        target.connect_accept(move |_, _| d.connected() && d.has_capability("files"));
        let r = row.clone();
        target.connect_enter(move |_, _, _| {
            r.add_css_class("drop-active");
            gdk::DragAction::COPY
        });
        let r = row.clone();
        target.connect_leave(move |_| r.remove_css_class("drop-active"));
        let d = dev.clone();
        let r = row.clone();
        target.connect_drop(move |_, value, _, _| {
            r.remove_css_class("drop-active");
            let Ok(list) = value.get::<gdk::FileList>() else {
                return false;
            };
            let paths: Vec<std::path::PathBuf> =
                list.files().iter().filter_map(|f| f.path()).collect();
            if paths.is_empty() {
                return false;
            }
            TetherApplication::default().send_files(&d, paths);
            true
        });
        row.add_controller(target);
        row
    }
}
