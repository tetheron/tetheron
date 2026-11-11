// SPDX-License-Identifier: GPL-3.0-or-later
//! `TransferObject`: GObject wrapper around a file [`Transfer`].

use std::cell::RefCell;

use gtk::glib;
use gtk::glib::prelude::*;
use gtk::glib::subclass::prelude::*;

use crate::backend::Transfer;

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::TransferObject)]
    pub struct TransferObject {
        /// Bumped on every update so rows can re-render.
        #[property(name = "revision", get)]
        pub revision: std::cell::Cell<u32>,
        #[property(name = "transfer-id", get, type = String, member = transfer_id)]
        #[property(name = "started-ms", get, type = u64, member = started_ms)]
        pub inner: RefCell<Transfer>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TransferObject {
        const NAME: &'static str = "TetherTransferObject";
        type Type = super::TransferObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for TransferObject {}
}

glib::wrapper! {
    pub struct TransferObject(ObjectSubclass<imp::TransferObject>);
}

impl TransferObject {
    pub fn new(t: Transfer) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().inner.borrow_mut() = t;
        obj
    }

    /// Current data (cloned).
    pub fn transfer(&self) -> Transfer {
        self.imp().inner.borrow().clone()
    }

    pub fn update(&self, t: Transfer) {
        self.imp().inner.replace(t);
        let imp = self.imp();
        imp.revision.set(imp.revision.get().wrapping_add(1));
        self.notify_revision();
    }
}
