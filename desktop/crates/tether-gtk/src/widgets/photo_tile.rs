// SPDX-License-Identifier: GPL-3.0-or-later
//! One cell of the Photos grid: square thumbnail, video duration badge,
//! selection check mark (a ring while the pointer is over the tile or the
//! grid is in selection mode; a click on it selects the tile).

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};

use crate::models::MediaItemObject;
use crate::util;

/// Edge length of a grid tile in logical pixels.
const TILE_PX: i32 = 140;

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::PhotoTile)]
    pub struct PhotoTile {
        pub picture: gtk::Picture,
        pub placeholder: gtk::Image,
        pub duration: gtk::Label,
        pub play: gtk::Image,
        pub check: gtk::Image,
        pub item: RefCell<Option<MediaItemObject>>,
        pub thumb_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub selection_binding: RefCell<Option<glib::Binding>>,
        /// Position in the list model (for context menus).
        pub position: Cell<u32>,
        #[property(get, set = Self::set_selected)]
        pub selected: Cell<bool>,
    }

    impl PhotoTile {
        fn set_selected(&self, v: bool) {
            self.selected.set(v);
            let obj = self.obj();
            if v {
                obj.add_css_class("selected");
            } else {
                obj.remove_css_class("selected");
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PhotoTile {
        const NAME: &'static str = "TetherPhotoTile";
        type Type = super::PhotoTile;
        type ParentType = adw::Bin;
    }

    #[glib::derived_properties]
    impl ObjectImpl for PhotoTile {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }

        fn dispose(&self) {
            self.obj().set_item(None);
        }
    }
    impl WidgetImpl for PhotoTile {}
    impl BinImpl for PhotoTile {}
}

glib::wrapper! {
    pub struct PhotoTile(ObjectSubclass<imp::PhotoTile>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for PhotoTile {
    fn default() -> Self {
        Self::new()
    }
}

impl PhotoTile {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.add_css_class("photo-tile");
        // GridView gives cells their natural height; request a square tile.
        self.set_size_request(TILE_PX, TILE_PX);
        let overlay = gtk::Overlay::new();
        imp.picture.set_content_fit(gtk::ContentFit::Cover);
        imp.picture.set_can_shrink(true);
        imp.picture.set_hexpand(true);
        imp.picture.set_vexpand(true);
        imp.picture.add_css_class("photo-picture");
        overlay.set_child(Some(&imp.picture));

        imp.placeholder
            .set_icon_name(Some("image-x-generic-symbolic"));
        imp.placeholder.set_pixel_size(28);
        imp.placeholder.add_css_class("dim-label");
        imp.placeholder.set_halign(gtk::Align::Center);
        imp.placeholder.set_valign(gtk::Align::Center);
        imp.placeholder.set_can_target(false);
        overlay.add_overlay(&imp.placeholder);

        imp.play
            .set_icon_name(Some("media-playback-start-symbolic"));
        imp.play.set_pixel_size(28);
        imp.play.add_css_class("photo-play");
        imp.play.set_halign(gtk::Align::Center);
        imp.play.set_valign(gtk::Align::Center);
        imp.play.set_can_target(false);
        imp.play.set_visible(false);
        overlay.add_overlay(&imp.play);

        imp.duration.add_css_class("photo-badge");
        imp.duration.add_css_class("caption");
        imp.duration.add_css_class("numeric");
        imp.duration.set_halign(gtk::Align::End);
        imp.duration.set_valign(gtk::Align::End);
        imp.duration.set_margin_end(6);
        imp.duration.set_margin_bottom(6);
        imp.duration.set_can_target(false);
        imp.duration.set_visible(false);
        overlay.add_overlay(&imp.duration);

        imp.check.set_icon_name(Some("object-select-symbolic"));
        imp.check.set_pixel_size(16);
        imp.check.add_css_class("photo-check");
        imp.check.set_halign(gtk::Align::End);
        imp.check.set_valign(gtk::Align::Start);
        imp.check.set_margin_end(6);
        imp.check.set_margin_top(6);
        imp.check.set_can_target(false);
        overlay.add_overlay(&imp.check);

        self.set_child(Some(&overlay));
    }

    pub fn item(&self) -> Option<MediaItemObject> {
        self.imp().item.borrow().clone()
    }

    pub fn position(&self) -> u32 {
        self.imp().position.get()
    }

    pub fn set_position(&self, pos: u32) {
        self.imp().position.set(pos);
    }

    /// Bind to an item (or unbind with `None`).
    pub fn set_item(&self, item: Option<&MediaItemObject>) {
        let imp = self.imp();
        if let (Some(old), Some(id)) = (imp.item.borrow().as_ref(), imp.thumb_handler.take()) {
            old.disconnect(id);
        }
        *imp.item.borrow_mut() = item.cloned();
        let Some(item) = item else {
            imp.picture.set_paintable(gdk::Paintable::NONE);
            return;
        };
        let weak = self.downgrade();
        let id = item.connect_thumbnail_notify(move |_| {
            if let Some(t) = weak.upgrade() {
                t.refresh_thumbnail();
            }
        });
        *imp.thumb_handler.borrow_mut() = Some(id);
        let data = item.item();
        imp.play.set_visible(data.is_video());
        imp.duration
            .set_visible(data.is_video() && data.duration_ms > 0);
        imp.duration
            .set_text(&util::format_duration(data.duration_ms));
        self.set_tooltip_text(Some(&format!(
            "{}\n{} {} · {}{}",
            data.name,
            util::day_label(data.date_ms),
            util::clock_time(data.date_ms),
            util::format_size(data.size),
            if data.album.is_empty() {
                String::new()
            } else {
                format!(" · {}", data.album)
            }
        )));
        self.refresh_thumbnail();
    }

    fn refresh_thumbnail(&self) {
        let imp = self.imp();
        let tex = imp.item.borrow().as_ref().and_then(|i| i.thumbnail());
        imp.placeholder.set_visible(tex.is_none());
        match tex {
            Some(t) => imp.picture.set_paintable(Some(&t)),
            None => imp.picture.set_paintable(gdk::Paintable::NONE),
        }
    }

    /// Mirror the list item's selection state.
    pub fn bind_selection(&self, list_item: &gtk::ListItem) {
        self.unbind_selection();
        let b = list_item
            .bind_property("selected", self, "selected")
            .sync_create()
            .build();
        *self.imp().selection_binding.borrow_mut() = Some(b);
    }

    pub fn unbind_selection(&self) {
        if let Some(b) = self.imp().selection_binding.take() {
            b.unbind();
        }
    }

    /// Whether a point of the tile (in its own coordinates) is on the check
    /// mark, with a margin that makes it easy to hit.
    pub fn check_hit(&self, x: f64, y: f64) -> bool {
        const MARGIN: f32 = 8.0;
        self.imp().check.compute_bounds(self).is_some_and(|b| {
            let (x, y) = (x as f32, y as f32);
            x >= b.x() - MARGIN
                && x <= b.x() + b.width() + MARGIN
                && y >= b.y() - MARGIN
                && y <= b.y() + b.height() + MARGIN
        })
    }

    /// The thumbnail as a drag icon.
    pub fn paintable(&self) -> Option<gdk::Paintable> {
        self.imp().picture.paintable()
    }
}
