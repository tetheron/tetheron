// SPDX-License-Identifier: GPL-3.0-or-later
//! `NotificationObject`: GObject wrapper around a [`Notification`].

use std::cell::RefCell;

use gtk::glib;
use gtk::glib::prelude::*;
use gtk::glib::subclass::prelude::*;

use crate::backend::Notification;

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::NotificationObject)]
    pub struct NotificationObject {
        /// Bumped on every update so rows can re-render.
        #[property(name = "revision", get)]
        pub revision: std::cell::Cell<u32>,
        #[property(name = "key", get, type = String, member = key)]
        #[property(name = "package", get, type = String, member = package)]
        #[property(name = "app-name", get, type = String, member = app_name)]
        #[property(name = "title", get, type = String, member = title)]
        #[property(name = "text", get, type = String, member = text)]
        #[property(name = "when-ms", get, type = u64, member = when_ms)]
        #[property(name = "icon-path", get, type = String, member = icon_path)]
        #[property(name = "app-icon-path", get, type = String, member = app_icon_path)]
        #[property(name = "has-reply", get = Self::has_reply, type = bool)]
        pub inner: RefCell<Notification>,
    }

    impl NotificationObject {
        fn has_reply(&self) -> bool {
            self.inner.borrow().reply_action().is_some()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for NotificationObject {
        const NAME: &'static str = "TetherNotificationObject";
        type Type = super::NotificationObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for NotificationObject {}
}

glib::wrapper! {
    pub struct NotificationObject(ObjectSubclass<imp::NotificationObject>);
}

impl NotificationObject {
    pub fn new(n: Notification) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().inner.borrow_mut() = n;
        obj
    }

    pub fn notification(&self) -> Notification {
        self.imp().inner.borrow().clone()
    }

    pub fn update(&self, n: Notification) {
        let old = self.imp().inner.replace(n);
        let imp = self.imp();
        imp.revision.set(imp.revision.get().wrapping_add(1));
        let new = imp.inner.borrow().clone();
        if old.title != new.title {
            self.notify_title();
        }
        if old.text != new.text {
            self.notify_text();
        }
        if old.app_name != new.app_name {
            self.notify_app_name();
        }
        if old.when_ms != new.when_ms {
            self.notify_when_ms();
        }
        if old.icon_path != new.icon_path {
            self.notify_icon_path();
        }
        if old.app_icon_path != new.app_icon_path {
            self.notify_app_icon_path();
        }
        self.notify_revision();
    }
}
