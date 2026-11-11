// SPDX-License-Identifier: GPL-3.0-or-later
//! `MediaItemObject`: GObject wrapper around a phone [`MediaItem`] plus the
//! client-side state the Photos grid needs (decoded thumbnail, fetched original).

use std::cell::{Cell, RefCell};

use gtk::gdk;
use gtk::glib;
use gtk::glib::prelude::*;
use gtk::glib::subclass::prelude::*;

use crate::backend::MediaItem;

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::MediaItemObject)]
    pub struct MediaItemObject {
        #[property(name = "id", get, type = String, member = id)]
        #[property(name = "name", get, type = String, member = name)]
        #[property(name = "date-ms", get, type = u64, member = date_ms)]
        #[property(name = "duration-ms", get, type = u64, member = duration_ms)]
        #[property(name = "thumb-path", get, type = String, member = thumb_path)]
        #[property(name = "is-video", get = Self::is_video, type = bool)]
        pub inner: RefCell<MediaItem>,
        /// Decoded thumbnail, once loaded.
        #[property(name = "thumbnail", get, set, nullable)]
        pub thumbnail: RefCell<Option<gdk::Texture>>,
        /// Path of the fetched original in the daemon cache, once known.
        pub fetched_path: RefCell<Option<String>>,
        /// `RequestThumbnail` already issued (avoid duplicate calls).
        pub thumb_requested: Cell<bool>,
        /// Thumbnail could not be produced; show a placeholder instead of retrying.
        pub thumb_failed: Cell<bool>,
    }

    impl MediaItemObject {
        fn is_video(&self) -> bool {
            self.inner.borrow().is_video()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaItemObject {
        const NAME: &'static str = "TetherMediaItemObject";
        type Type = super::MediaItemObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for MediaItemObject {}
}

glib::wrapper! {
    pub struct MediaItemObject(ObjectSubclass<imp::MediaItemObject>);
}

impl MediaItemObject {
    pub fn new(item: MediaItem) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().inner.borrow_mut() = item;
        obj
    }

    /// Current data (cloned).
    pub fn item(&self) -> MediaItem {
        self.imp().inner.borrow().clone()
    }

    pub fn update(&self, item: MediaItem) {
        let old = self.imp().inner.replace(item);
        let new = self.imp().inner.borrow().clone();
        if old.thumb_path != new.thumb_path {
            self.notify_thumb_path();
        }
    }

    /// Record the daemon's cached thumbnail path (from `ThumbnailReady`).
    pub fn set_thumb_path(&self, path: &str) {
        let mut item = self.item();
        if item.thumb_path != path {
            item.thumb_path = path.to_owned();
            self.update(item);
        }
    }

    pub fn fetched_path(&self) -> Option<String> {
        self.imp().fetched_path.borrow().clone()
    }

    pub fn set_fetched_path(&self, path: Option<String>) {
        *self.imp().fetched_path.borrow_mut() = path;
    }

    pub fn thumb_requested(&self) -> bool {
        self.imp().thumb_requested.get()
    }

    pub fn set_thumb_requested(&self, v: bool) {
        self.imp().thumb_requested.set(v);
    }

    pub fn thumb_failed(&self) -> bool {
        self.imp().thumb_failed.get()
    }

    pub fn set_thumb_failed(&self, v: bool) {
        self.imp().thumb_failed.set(v);
    }
}
