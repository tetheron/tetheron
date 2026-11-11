// SPDX-License-Identifier: GPL-3.0-or-later
//! `ConversationObject`: GObject wrapper around a [`Conversation`] (one SMS/MMS thread).

use std::cell::RefCell;

use gtk::glib;
use gtk::glib::prelude::*;
use gtk::glib::subclass::prelude::*;

use crate::backend::Conversation;

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::ConversationObject)]
    pub struct ConversationObject {
        /// Bumped on every update so rows can re-render.
        #[property(name = "revision", get)]
        pub revision: std::cell::Cell<u32>,
        #[property(name = "thread-id", get, type = String, member = thread_id)]
        #[property(name = "snippet", get, type = String, member = snippet)]
        #[property(name = "date-ms", get, type = u64, member = date_ms)]
        #[property(name = "unread-count", get, type = u32, member = unread_count)]
        #[property(name = "photo-path", get, type = String, member = photo_path)]
        #[property(name = "title", get = Self::title, type = String)]
        #[property(name = "is-group", get = Self::is_group, type = bool)]
        pub inner: RefCell<Conversation>,
    }

    impl ConversationObject {
        fn title(&self) -> String {
            self.inner.borrow().title()
        }
        fn is_group(&self) -> bool {
            self.inner.borrow().is_group()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ConversationObject {
        const NAME: &'static str = "TetherConversationObject";
        type Type = super::ConversationObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for ConversationObject {}
}

glib::wrapper! {
    pub struct ConversationObject(ObjectSubclass<imp::ConversationObject>);
}

impl ConversationObject {
    pub fn new(c: Conversation) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().inner.borrow_mut() = c;
        obj
    }

    /// Current data (cloned).
    pub fn conversation(&self) -> Conversation {
        self.imp().inner.borrow().clone()
    }

    pub fn addresses(&self) -> Vec<String> {
        self.imp().inner.borrow().addresses.clone()
    }

    /// Replace the data and notify changed properties.
    pub fn update(&self, c: Conversation) {
        let old = self.imp().inner.replace(c);
        let imp = self.imp();
        imp.revision.set(imp.revision.get().wrapping_add(1));
        let new = imp.inner.borrow().clone();
        if old.title() != new.title() {
            self.notify_title();
        }
        if old.snippet != new.snippet {
            self.notify_snippet();
        }
        if old.date_ms != new.date_ms {
            self.notify_date_ms();
        }
        if old.unread_count != new.unread_count {
            self.notify_unread_count();
        }
        if old.photo_path != new.photo_path {
            self.notify_photo_path();
        }
        if old.is_group() != new.is_group() {
            self.notify_is_group();
        }
        self.notify_revision();
    }

    /// Desktop-local: the thread has been viewed.
    pub fn set_unread_count(&self, n: u32) {
        let mut c = self.conversation();
        if c.unread_count != n {
            c.unread_count = n;
            self.update(c);
        }
    }
}
