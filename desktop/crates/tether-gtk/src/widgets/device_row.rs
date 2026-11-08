// SPDX-License-Identifier: GPL-3.0-or-later
//! Sidebar row for a device: kind icon, name, status line, battery glyph.

use crate::models::DeviceObject;
use adw::prelude::*;

pub struct DeviceRow;

impl DeviceRow {
    /// Build an `AdwActionRow` bound to the device's properties.
    pub fn build(dev: &DeviceObject) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .activatable(true)
            .selectable(true)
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
        row
    }
}
