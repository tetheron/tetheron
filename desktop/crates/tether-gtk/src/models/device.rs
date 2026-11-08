// SPDX-License-Identifier: GPL-3.0-or-later
//! `DeviceObject`: GObject wrapper around a [`DeviceSnapshot`] plus the
//! device's live notification list.

use std::cell::RefCell;

use gtk::gio;
use gtk::glib;
use gtk::glib::subclass::prelude::*;
use gtk::prelude::*;

use crate::backend::{DeviceKind, DeviceSnapshot, Notification, PairState};
use crate::models::NotificationObject;
use crate::util;

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::DeviceObject)]
    pub struct DeviceObject {
        #[property(name = "id", get, type = String, member = id)]
        #[property(name = "name", get, type = String, member = name)]
        #[property(name = "paired", get, type = bool, member = paired)]
        #[property(name = "connected", get, type = bool, member = connected)]
        #[property(name = "reachable", get, type = bool, member = reachable)]
        #[property(name = "pairing-sas", get, type = String, member = pairing_sas)]
        #[property(name = "battery-level", get, type = i32, member = battery_level)]
        #[property(name = "battery-charging", get, type = bool, member = battery_charging)]
        #[property(name = "model", get, type = String, member = model)]
        #[property(name = "manufacturer", get, type = String, member = manufacturer)]
        #[property(name = "os-version", get, type = String, member = os_version)]
        #[property(name = "kind", get = Self::kind_name, type = String)]
        #[property(name = "pair-state", get = Self::pair_state_name, type = String)]
        #[property(name = "icon-name", get = Self::icon_name, type = String)]
        #[property(name = "status-line", get = Self::status_line, type = String)]
        #[property(name = "battery-icon-name", get = Self::battery_icon_name, type = String)]
        pub snapshot: RefCell<DeviceSnapshot>,
        /// `NotificationObject`s, newest first.
        pub notifications: gio::ListStore,
    }

    impl Default for DeviceObject {
        fn default() -> Self {
            Self {
                snapshot: RefCell::new(DeviceSnapshot {
                    battery_level: -1,
                    ..Default::default()
                }),
                notifications: gio::ListStore::new::<NotificationObject>(),
            }
        }
    }

    impl DeviceObject {
        fn kind_name(&self) -> String {
            self.snapshot.borrow().kind.as_str().to_owned()
        }
        fn pair_state_name(&self) -> String {
            self.snapshot.borrow().pair_state.as_str().to_owned()
        }
        fn icon_name(&self) -> String {
            self.snapshot.borrow().kind.icon_name().to_owned()
        }
        fn status_line(&self) -> String {
            util::status_line(&self.snapshot.borrow())
        }
        fn battery_icon_name(&self) -> String {
            let s = self.snapshot.borrow();
            util::battery_icon_name(s.battery_level, s.battery_charging).to_owned()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DeviceObject {
        const NAME: &'static str = "TetherDeviceObject";
        type Type = super::DeviceObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for DeviceObject {}
}

glib::wrapper! {
    pub struct DeviceObject(ObjectSubclass<imp::DeviceObject>);
}

impl DeviceObject {
    pub fn new(snapshot: DeviceSnapshot) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().snapshot.borrow_mut() = snapshot;
        obj
    }

    /// Current snapshot (cloned).
    pub fn snapshot(&self) -> DeviceSnapshot {
        self.imp().snapshot.borrow().clone()
    }

    pub fn kind_enum(&self) -> DeviceKind {
        self.imp().snapshot.borrow().kind
    }

    pub fn pair_state_enum(&self) -> PairState {
        self.imp().snapshot.borrow().pair_state
    }

    /// Replace the snapshot and emit `notify` for every property that changed.
    pub fn update(&self, new: DeviceSnapshot) {
        let old = self.imp().snapshot.replace(new.clone());
        if old == new {
            return;
        }
        macro_rules! changed {
            ($field:ident, $notify:ident) => {
                if old.$field != new.$field {
                    self.$notify();
                }
            };
        }
        changed!(id, notify_id);
        changed!(name, notify_name);
        changed!(paired, notify_paired);
        changed!(connected, notify_connected);
        changed!(reachable, notify_reachable);
        changed!(pairing_sas, notify_pairing_sas);
        changed!(battery_level, notify_battery_level);
        changed!(battery_charging, notify_battery_charging);
        changed!(model, notify_model);
        changed!(manufacturer, notify_manufacturer);
        changed!(os_version, notify_os_version);
        changed!(kind, notify_kind);
        changed!(pair_state, notify_pair_state);
        if old.kind != new.kind {
            self.notify_icon_name();
        }
        if old.battery_level != new.battery_level || old.battery_charging != new.battery_charging {
            self.notify_battery_icon_name();
        }
        if util::status_line(&old) != util::status_line(&new) {
            self.notify_status_line();
        }
    }

    /// The device's notification list model (newest first).
    pub fn notifications(&self) -> &gio::ListStore {
        &self.imp().notifications
    }

    /// Replace the whole notification list.
    pub fn set_notifications(&self, mut list: Vec<Notification>) {
        list.sort_by(|a, b| b.when_ms.cmp(&a.when_ms));
        let objs: Vec<NotificationObject> = list.into_iter().map(NotificationObject::new).collect();
        self.imp()
            .notifications
            .splice(0, self.imp().notifications.n_items(), &objs);
    }

    /// Insert or update one notification. Returns the object.
    pub fn upsert_notification(&self, n: Notification) -> NotificationObject {
        let store = &self.imp().notifications;
        if let Some(existing) = self.find_notification(&n.key) {
            existing.update(n);
            return existing;
        }
        let obj = NotificationObject::new(n);
        // Keep newest first.
        let when = obj.when_ms();
        let mut pos = 0;
        while pos < store.n_items() {
            let item = store
                .item(pos)
                .and_downcast::<NotificationObject>()
                .expect("store holds NotificationObject");
            if item.when_ms() <= when {
                break;
            }
            pos += 1;
        }
        store.insert(pos, &obj);
        obj
    }

    pub fn remove_notification(&self, key: &str) {
        let store = &self.imp().notifications;
        for i in 0..store.n_items() {
            let item = store
                .item(i)
                .and_downcast::<NotificationObject>()
                .expect("store holds NotificationObject");
            if item.key() == key {
                store.remove(i);
                return;
            }
        }
    }

    pub fn find_notification(&self, key: &str) -> Option<NotificationObject> {
        let store = &self.imp().notifications;
        (0..store.n_items())
            .filter_map(|i| store.item(i).and_downcast::<NotificationObject>())
            .find(|n| n.key() == key)
    }

    pub fn clear_notifications(&self) {
        self.imp().notifications.remove_all();
    }
}
