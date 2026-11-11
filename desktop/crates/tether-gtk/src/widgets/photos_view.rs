// SPDX-License-Identifier: GPL-3.0-or-later
//! Photos tab: lazily thumbnailed grid of the phone's camera roll with
//! infinite scroll (`GetMediaItems` + `before_ms`), kind and album filters,
//! selection mode with Open / Save as / Copy / Delete, drag-out as files
//! (fetching the original on demand) and the two-step delete confirmation.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

use adw::prelude::*;
use adw::subclass::prelude::*;
use futures::channel::oneshot;
use gtk::{gdk, gio, glib};
use tracing::{debug, warn};

use crate::application::TetherApplication;
use crate::backend::MediaKind;
use crate::dialogs::image_viewer;
use crate::models::{DeviceObject, MediaItemObject};
use crate::util;
use crate::widgets::file_provider::PathFuture;
use crate::widgets::{DeferredFileProvider, PhotoTile};

/// Items per page.
const PAGE: u32 = 60;
/// Requested thumbnail edge.
const THUMB_PX: u32 = 256;
/// Load the next page when this close (px) to the end.
const LOAD_MORE_PX: f64 = 800.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PhotosView {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub store: OnceCell<gio::ListStore>,
        pub selection: OnceCell<gtk::MultiSelection>,
        pub index: RefCell<HashMap<String, MediaItemObject>>,
        pub grid: gtk::GridView,
        pub scroller: gtk::ScrolledWindow,
        pub stack: gtk::Stack,
        pub banner: adw::Banner,
        pub kind_buttons: RefCell<Vec<gtk::ToggleButton>>,
        pub album_dropdown: gtk::DropDown,
        pub albums: RefCell<Vec<String>>,
        pub select_button: gtk::ToggleButton,
        pub refresh_button: gtk::Button,
        pub action_bar: gtk::ActionBar,
        pub count_label: gtk::Label,
        pub menu: OnceCell<gtk::PopoverMenu>,
        pub kind: Cell<MediaKind>,
        pub album: RefCell<String>,
        pub before_ms: Cell<u64>,
        pub more: Cell<bool>,
        pub loading: Cell<bool>,
        pub loaded_once: Cell<bool>,
        pub generation: Cell<u32>,
        pub selection_mode: Cell<bool>,
        pub fetch_waiters: RefCell<HashMap<String, Vec<oneshot::Sender<Option<String>>>>>,
        pub fetch_in_flight: RefCell<HashSet<String>>,
        pub pending_deletes: RefCell<HashSet<String>>,
        pub context_item: RefCell<Option<MediaItemObject>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PhotosView {
        const NAME: &'static str = "TetherPhotosView";
        type Type = super::PhotosView;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for PhotosView {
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
            if let Some(m) = self.menu.get() {
                m.unparent();
            }
        }
    }
    impl WidgetImpl for PhotosView {}
    impl BinImpl for PhotosView {}
}

glib::wrapper! {
    pub struct PhotosView(ObjectSubclass<imp::PhotosView>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PhotosView {
    pub fn new(device: &DeviceObject) -> Self {
        let view: Self = glib::Object::new();
        view.imp().device.set(device.clone()).expect("fresh view");
        view.bind_device(device);
        view
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn selection(&self) -> &gtk::MultiSelection {
        self.imp().selection.get().expect("built")
    }

    fn store(&self) -> &gio::ListStore {
        self.imp().store.get().expect("built")
    }

    fn build_ui(&self) {
        let imp = self.imp();
        imp.store
            .set(gio::ListStore::new::<MediaItemObject>())
            .expect("fresh view");
        imp.more.set(true);
        let toolbar_view = adw::ToolbarView::new();

        // --- Filter toolbar ----------------------------------------------------
        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        toolbar.set_margin_start(10);
        toolbar.set_margin_end(10);
        toolbar.set_margin_top(6);
        toolbar.set_margin_bottom(6);
        let kinds = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        kinds.add_css_class("linked");
        let mut first: Option<gtk::ToggleButton> = None;
        for kind in MediaKind::ALL {
            let b = gtk::ToggleButton::with_label(kind.label());
            if let Some(f) = &first {
                b.set_group(Some(f));
            } else {
                b.set_active(true);
                first = Some(b.clone());
            }
            let view = self.clone();
            b.connect_toggled(move |btn| {
                if btn.is_active() && view.imp().kind.get() != kind {
                    view.imp().kind.set(kind);
                    view.reload();
                }
            });
            kinds.append(&b);
            imp.kind_buttons.borrow_mut().push(b);
        }
        let kinds_scroller = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .propagate_natural_width(true)
            .child(&kinds)
            .build();
        kinds_scroller.set_hexpand(true);
        kinds_scroller.set_halign(gtk::Align::Start);
        toolbar.append(&kinds_scroller);

        imp.album_dropdown
            .set_model(Some(&gtk::StringList::new(&["All albums"])));
        imp.album_dropdown.set_tooltip_text(Some("Album"));
        let view = self.clone();
        imp.album_dropdown.connect_selected_notify(move |dd| {
            let imp = view.imp();
            let album = if dd.selected() == 0 {
                String::new()
            } else {
                imp.albums
                    .borrow()
                    .get(dd.selected() as usize - 1)
                    .cloned()
                    .unwrap_or_default()
            };
            if *imp.album.borrow() != album {
                *imp.album.borrow_mut() = album;
                view.reload();
            }
        });
        toolbar.append(&imp.album_dropdown);

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        toolbar.append(&spacer);

        imp.refresh_button.set_icon_name("view-refresh-symbolic");
        imp.refresh_button.add_css_class("flat");
        imp.refresh_button
            .set_tooltip_text(Some("Reload the photo index from the phone"));
        let view = self.clone();
        imp.refresh_button.connect_clicked(move |_| view.reload());
        toolbar.append(&imp.refresh_button);

        imp.select_button.set_icon_name("selection-mode-symbolic");
        imp.select_button.add_css_class("flat");
        imp.select_button.set_tooltip_text(Some("Select photos"));
        let view = self.clone();
        imp.select_button
            .connect_toggled(move |b| view.set_selection_mode(b.is_active()));
        toolbar.append(&imp.select_button);
        toolbar_view.add_top_bar(&toolbar);

        // --- Banner + grid -----------------------------------------------------
        imp.banner
            .set_title("Confirm the deletion on your phone to finish");
        imp.banner.set_revealed(false);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&imp.banner);

        let selection = gtk::MultiSelection::new(Some(self.store().clone()));
        imp.selection.set(selection.clone()).expect("fresh view");
        let factory = gtk::SignalListItemFactory::new();
        let view = self.clone();
        factory.connect_setup(move |_, obj| {
            let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let tile = PhotoTile::new();
            view.attach_tile_controllers(&tile);
            list_item.set_child(Some(&tile));
        });
        let view = self.clone();
        factory.connect_bind(move |_, obj| {
            let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(tile) = list_item.child().and_downcast::<PhotoTile>() else {
                return;
            };
            let Some(item) = list_item.item().and_downcast::<MediaItemObject>() else {
                return;
            };
            tile.set_position(list_item.position());
            tile.set_item(Some(&item));
            tile.bind_selection(list_item);
            view.ensure_thumbnail(&item);
        });
        factory.connect_unbind(move |_, obj| {
            let Some(list_item) = obj.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            if let Some(tile) = list_item.child().and_downcast::<PhotoTile>() {
                tile.unbind_selection();
                tile.set_item(None);
            }
        });
        imp.grid.set_model(Some(&selection));
        imp.grid.set_factory(Some(&factory));
        imp.grid.set_min_columns(2);
        imp.grid.set_max_columns(10);
        imp.grid.set_single_click_activate(true);
        imp.grid.set_enable_rubberband(false);
        imp.grid.add_css_class("photo-grid");
        let view = self.clone();
        imp.grid.connect_activate(move |_, pos| {
            if view.imp().selection_mode.get() {
                return;
            }
            if let Some(item) = view.store().item(pos).and_downcast::<MediaItemObject>() {
                view.open_items(vec![item]);
            }
        });

        imp.scroller.set_child(Some(&imp.grid));
        imp.scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        imp.scroller.set_vexpand(true);
        let view = self.clone();
        imp.scroller
            .vadjustment()
            .connect_value_changed(move |adj| {
                if adj.value() + adj.page_size() >= adj.upper() - LOAD_MORE_PX {
                    view.load_more();
                }
            });
        // When a page does not fill the viewport, keep loading.
        let view = self.clone();
        imp.scroller.vadjustment().connect_changed(move |adj| {
            if adj.upper() <= adj.page_size() + LOAD_MORE_PX {
                view.load_more();
            }
        });

        let empty = adw::StatusPage::builder()
            .icon_name("image-x-generic-symbolic")
            .title("No photos")
            .description(
                "Nothing matches this filter, or the phone has not shared its photo index yet.",
            )
            .build();
        let loading = gtk::Spinner::builder()
            .spinning(true)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .width_request(32)
            .height_request(32)
            .build();
        imp.stack.add_named(&loading, Some("loading"));
        imp.stack.add_named(&imp.scroller, Some("grid"));
        imp.stack.add_named(&empty, Some("empty"));
        imp.stack.set_vexpand(true);
        content.append(&imp.stack);
        toolbar_view.set_content(Some(&content));

        // --- Selection action bar ------------------------------------------------
        imp.count_label.add_css_class("heading");
        imp.count_label.set_margin_start(6);
        imp.action_bar.pack_start(&imp.count_label);
        let actions = gio::SimpleActionGroup::new();
        for (name, cb) in [
            ("open", Self::action_open as fn(&Self)),
            ("save", Self::action_save),
            ("copy", Self::action_copy),
            ("delete", Self::action_delete),
            ("select-all", Self::action_select_all),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let view = self.clone();
            action.connect_activate(move |_, _| cb(&view));
            actions.add_action(&action);
        }
        self.insert_action_group("photos", Some(&actions));
        // Icon buttons keep the bar narrow enough for phone-width windows.
        for (icon, action, tip) in [
            (
                "document-open-symbolic",
                "photos.open",
                "Open — download and open with the default application",
            ),
            (
                "document-save-symbolic",
                "photos.save",
                "Save as… — download and save a copy",
            ),
            ("edit-copy-symbolic", "photos.copy", "Copy to the clipboard"),
        ] {
            let b = gtk::Button::from_icon_name(icon);
            b.set_action_name(Some(action));
            b.set_tooltip_text(Some(tip));
            imp.action_bar.pack_end(&b);
        }
        let del = gtk::Button::from_icon_name("user-trash-symbolic");
        del.set_action_name(Some("photos.delete"));
        del.add_css_class("destructive-action");
        del.set_tooltip_text(Some("Delete from the phone"));
        imp.action_bar.pack_start(&del);
        imp.action_bar.set_revealed(false);
        toolbar_view.add_bottom_bar(&imp.action_bar);

        // Context menu.
        let model = gio::Menu::new();
        model.append(Some("Open"), Some("photos.open"));
        model.append(Some("Save as…"), Some("photos.save"));
        model.append(Some("Copy"), Some("photos.copy"));
        let section = gio::Menu::new();
        section.append(Some("Select all"), Some("photos.select-all"));
        model.append_section(None, &section);
        let danger = gio::Menu::new();
        danger.append(Some("Delete from phone"), Some("photos.delete"));
        model.append_section(None, &danger);
        let menu = gtk::PopoverMenu::from_model(Some(&model));
        menu.set_parent(&imp.grid);
        menu.set_has_arrow(false);
        let view = self.clone();
        menu.connect_closed(move |_| {
            view.imp().context_item.borrow_mut().take();
        });
        imp.menu.set(menu).expect("fresh view");

        let view = self.clone();
        selection.connect_selection_changed(move |_, _, _| view.update_count());

        self.set_child(Some(&toolbar_view));
    }

    fn attach_tile_controllers(&self, tile: &PhotoTile) {
        // Right click → context menu on that item.
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_SECONDARY);
        let view = self.clone();
        let t = tile.clone();
        click.connect_pressed(move |gesture, _, x, y| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let Some(item) = t.item() else { return };
            let imp = view.imp();
            if !imp.selection_mode.get() || !view.selection().is_selected(t.position()) {
                view.selection().select_item(t.position(), true);
            }
            *imp.context_item.borrow_mut() = Some(item);
            let Some(menu) = imp.menu.get() else { return };
            if let Some(p) =
                t.compute_point(&imp.grid, &gtk::graphene::Point::new(x as f32, y as f32))
            {
                menu.set_pointing_to(Some(&gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
            }
            menu.popup();
        });
        tile.add_controller(click);

        // Selection mode: a plain click toggles the item (GtkGridView would
        // otherwise replace the selection unless Ctrl is held).
        let toggle = gtk::GestureClick::new();
        toggle.set_button(gdk::BUTTON_PRIMARY);
        toggle.set_propagation_phase(gtk::PropagationPhase::Capture);
        let view = self.clone();
        let t = tile.clone();
        toggle.connect_pressed(move |gesture, _, _, _| {
            if !view.imp().selection_mode.get() {
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let pos = t.position();
            let sel = view.selection();
            if sel.is_selected(pos) {
                sel.unselect_item(pos);
            } else {
                sel.select_item(pos, false);
            }
        });
        tile.add_controller(toggle);

        // Drag out as a file.
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::COPY);
        let view = self.clone();
        let t = tile.clone();
        drag.connect_prepare(move |source, _, _| {
            let item = t.item()?;
            if let Some(p) = t.paintable() {
                source.set_icon(Some(&p), 32, 32);
            }
            Some(view.content_for(&item))
        });
        tile.add_controller(drag);
    }

    fn bind_device(&self, device: &DeviceObject) {
        let imp = self.imp();
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_thumbnail_ready(move |_, id, path| {
                if let Some(v) = weak.upgrade() {
                    v.on_thumbnail_ready(id, path);
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_media_fetched(move |_, _, id, path| {
                if let Some(v) = weak.upgrade() {
                    v.on_media_fetched(id, path);
                }
            }));
        let weak = self.downgrade();
        imp.handlers.borrow_mut().push(device.connect_media_deleted(
            move |_, rid, deleted, failed, needs| {
                if let Some(v) = weak.upgrade() {
                    v.on_media_deleted(rid, deleted, failed, needs);
                }
            },
        ));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_media_items_changed(move |_| {
                if let Some(v) = weak.upgrade() {
                    if v.imp().loaded_once.get() {
                        v.reload();
                    }
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_connected_notify(move |d| {
                if let Some(v) = weak.upgrade() {
                    if d.connected() && v.is_mapped() && v.store().n_items() == 0 {
                        v.reload();
                    }
                }
            }));
        imp.stack.set_visible_child_name("loading");
    }

    /// The tab became visible: load on first show.
    pub fn shown(&self) {
        let imp = self.imp();
        if !imp.loaded_once.get() {
            imp.loaded_once.set(true);
            self.load_albums();
            self.reload();
        }
    }

    // ---------------------------------------------------------------------
    // Loading
    // ---------------------------------------------------------------------

    fn reload(&self) {
        let imp = self.imp();
        imp.generation.set(imp.generation.get().wrapping_add(1));
        imp.loading.set(false);
        imp.before_ms.set(0);
        imp.more.set(true);
        self.store().remove_all();
        imp.index.borrow_mut().clear();
        imp.stack.set_visible_child_name("loading");
        self.load_more();
    }

    fn load_more(&self) {
        let imp = self.imp();
        if imp.loading.get() || !imp.more.get() || !imp.loaded_once.get() {
            return;
        }
        let dev = self.device();
        if !dev.has_capability("photos") {
            imp.stack.set_visible_child_name("empty");
            return;
        }
        imp.loading.set(true);
        let gen = imp.generation.get();
        let kind = imp.kind.get();
        let album = imp.album.borrow().clone();
        let before = imp.before_ms.get();
        let backend = TetherApplication::default().backend();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let result = backend
                .get_media_items(&dev.id(), kind, PAGE, before, &album)
                .await;
            let imp = view.imp();
            if imp.generation.get() != gen {
                return;
            }
            imp.loading.set(false);
            match result {
                Ok(page) => {
                    let mut added = Vec::new();
                    {
                        let mut index = imp.index.borrow_mut();
                        for item in page.items {
                            if index.contains_key(&item.id) {
                                continue;
                            }
                            imp.before_ms.set(item.date_ms);
                            let obj = MediaItemObject::new(item);
                            index.insert(obj.id(), obj.clone());
                            added.push(obj);
                        }
                    }
                    imp.more.set(page.more && !added.is_empty());
                    view.store().extend_from_slice(&added);
                    imp.stack
                        .set_visible_child_name(if view.store().n_items() == 0 {
                            "empty"
                        } else {
                            "grid"
                        });
                }
                Err(e) => {
                    imp.more.set(false);
                    if view.store().n_items() == 0 {
                        imp.stack.set_visible_child_name("empty");
                    }
                    TetherApplication::default().toast(&format!("Could not load photos: {e}"));
                }
            }
        });
    }

    fn load_albums(&self) {
        let dev = self.device();
        if !dev.has_capability("photos") {
            return;
        }
        let backend = TetherApplication::default().backend();
        let view = self.clone();
        glib::spawn_future_local(async move {
            match backend.get_albums(&dev.id()).await {
                Ok(mut albums) => {
                    albums.retain(|a| !a.is_empty());
                    let imp = view.imp();
                    let mut labels = vec!["All albums".to_owned()];
                    labels.extend(albums.iter().cloned());
                    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                    *imp.albums.borrow_mut() = albums;
                    imp.album_dropdown
                        .set_model(Some(&gtk::StringList::new(&refs)));
                    imp.album_dropdown.set_visible(labels.len() > 1);
                }
                Err(e) => debug!("GetAlbums failed: {e}"),
            }
        });
    }

    // ---------------------------------------------------------------------
    // Thumbnails
    // ---------------------------------------------------------------------

    fn ensure_thumbnail(&self, item: &MediaItemObject) {
        if item.thumbnail().is_some() || item.thumb_failed() {
            return;
        }
        let path = item.thumb_path();
        if !path.is_empty() {
            self.decode_thumbnail(item, &path);
            return;
        }
        if item.thumb_requested() {
            return;
        }
        item.set_thumb_requested(true);
        let backend = TetherApplication::default().backend();
        let dev_id = self.device().id();
        let item = item.clone();
        let view = self.clone();
        glib::spawn_future_local(async move {
            match backend
                .request_thumbnail(&dev_id, &item.id(), THUMB_PX)
                .await
            {
                Ok(path) if !path.is_empty() => {
                    item.set_thumb_path(&path);
                    view.decode_thumbnail(&item, &path);
                }
                Ok(_) => {} // ThumbnailReady follows
                Err(e) => {
                    debug!(id = %item.id(), "RequestThumbnail failed: {e}");
                    item.set_thumb_failed(true);
                }
            }
        });
    }

    fn decode_thumbnail(&self, item: &MediaItemObject, path: &str) {
        let item = item.clone();
        let path = path.to_owned();
        glib::spawn_future_local(async move {
            let p = path.clone();
            match gio::spawn_blocking(move || gdk::Texture::from_filename(&p)).await {
                Ok(Ok(tex)) => item.set_thumbnail(Some(tex)),
                Ok(Err(e)) => {
                    debug!(path, "cannot decode thumbnail: {e}");
                    item.set_thumb_failed(true);
                }
                Err(_) => item.set_thumb_failed(true),
            }
        });
    }

    fn on_thumbnail_ready(&self, id: &str, path: &str) {
        let item = self.imp().index.borrow().get(id).cloned();
        let Some(item) = item else { return };
        if path.is_empty() {
            item.set_thumb_failed(true);
            return;
        }
        item.set_thumb_path(path);
        self.decode_thumbnail(&item, path);
    }

    // ---------------------------------------------------------------------
    // Fetching originals
    // ---------------------------------------------------------------------

    /// Resolve to the cached original (fetching it if needed).
    fn fetch(&self, item: &MediaItemObject) -> PathFuture {
        let (tx, fut) = DeferredFileProvider::channel();
        if let Some(p) = item.fetched_path() {
            let _ = tx.send(Some(p));
            return fut;
        }
        let imp = self.imp();
        let id = item.id();
        imp.fetch_waiters
            .borrow_mut()
            .entry(id.clone())
            .or_default()
            .push(tx);
        if imp.fetch_in_flight.borrow_mut().insert(id.clone()) {
            let backend = TetherApplication::default().backend();
            let dev_id = self.device().id();
            let view = self.clone();
            glib::spawn_future_local(async move {
                if let Err(e) = backend.fetch_media(&dev_id, &id).await {
                    warn!(id, "FetchMedia failed: {e}");
                    view.on_media_fetched(&id, "");
                }
            });
        }
        fut
    }

    fn on_media_fetched(&self, id: &str, path: &str) {
        let imp = self.imp();
        imp.fetch_in_flight.borrow_mut().remove(id);
        if let Some(item) = imp.index.borrow().get(id) {
            if !path.is_empty() {
                item.set_fetched_path(Some(path.to_owned()));
            }
        }
        let waiters = imp
            .fetch_waiters
            .borrow_mut()
            .remove(id)
            .unwrap_or_default();
        for tx in waiters {
            let _ = tx.send(if path.is_empty() {
                None
            } else {
                Some(path.to_owned())
            });
        }
    }

    /// Drag content: the file list when cached, a deferred provider otherwise.
    fn content_for(&self, item: &MediaItemObject) -> gdk::ContentProvider {
        if let Some(p) = item.fetched_path() {
            let list = gdk::FileList::from_array(&[gio::File::for_path(p)]);
            return gdk::ContentProvider::for_value(&list.to_value());
        }
        DeferredFileProvider::new(self.fetch(item)).upcast()
    }

    // ---------------------------------------------------------------------
    // Selection and actions
    // ---------------------------------------------------------------------

    fn set_selection_mode(&self, on: bool) {
        let imp = self.imp();
        imp.selection_mode.set(on);
        imp.grid.set_single_click_activate(!on);
        imp.grid.set_enable_rubberband(on);
        if on {
            imp.grid.add_css_class("selection-mode");
        } else {
            imp.grid.remove_css_class("selection-mode");
            self.selection().unselect_all();
        }
        if imp.select_button.is_active() != on {
            imp.select_button.set_active(on);
        }
        self.update_count();
    }

    fn selected_items(&self) -> Vec<MediaItemObject> {
        let imp = self.imp();
        if let Some(ctx) = imp.context_item.borrow().clone() {
            if !imp.selection_mode.get() {
                return vec![ctx];
            }
        }
        let sel = self.selection();
        let bitset = sel.selection();
        let mut out = Vec::new();
        if let Some((iter, first)) = gtk::BitsetIter::init_first(&bitset) {
            if let Some(i) = self.store().item(first).and_downcast::<MediaItemObject>() {
                out.push(i);
            }
            for pos in iter {
                if let Some(i) = self.store().item(pos).and_downcast::<MediaItemObject>() {
                    out.push(i);
                }
            }
        }
        if out.is_empty() {
            if let Some(ctx) = imp.context_item.borrow().clone() {
                out.push(ctx);
            }
        }
        out
    }

    fn update_count(&self) {
        let imp = self.imp();
        let n = self.selection().selection().size();
        imp.action_bar
            .set_revealed(imp.selection_mode.get() && n > 0);
        imp.count_label.set_text(&match n {
            1 => "1 selected".to_owned(),
            n => format!("{n} selected"),
        });
    }

    fn action_select_all(&self) {
        self.set_selection_mode(true);
        self.selection().select_all();
    }

    fn action_open(&self) {
        self.open_items(self.selected_items());
    }

    fn open_items(&self, items: Vec<MediaItemObject>) {
        for item in items {
            let fut = self.fetch(&item);
            let name = item.name();
            glib::spawn_future_local(async move {
                match fut.await {
                    Ok(Some(path)) => image_viewer::open_with_default_app(&path),
                    _ => TetherApplication::default()
                        .toast(&format!("Could not download {name} from the phone")),
                }
            });
        }
    }

    fn action_save(&self) {
        let items = self.selected_items();
        if items.is_empty() {
            return;
        }
        let root = self.root().and_downcast::<gtk::Window>();
        let view = self.clone();
        glib::spawn_future_local(async move {
            if items.len() == 1 {
                let item = &items[0];
                let dialog = gtk::FileDialog::builder()
                    .title("Save photo as")
                    .initial_name(item.name())
                    .modal(true)
                    .build();
                let dest = match dialog.save_future(root.as_ref()).await {
                    Ok(d) => d,
                    Err(_) => return,
                };
                view.copy_to(item, dest).await;
            } else {
                let dialog = gtk::FileDialog::builder()
                    .title("Save photos to folder")
                    .modal(true)
                    .build();
                let folder = match dialog.select_folder_future(root.as_ref()).await {
                    Ok(f) => f,
                    Err(_) => return,
                };
                let n = items.len();
                for item in &items {
                    view.copy_to(item, folder.child(item.name())).await;
                }
                TetherApplication::default().toast(&format!("Saved {n} files"));
            }
        });
    }

    async fn copy_to(&self, item: &MediaItemObject, dest: gio::File) {
        let fut = self.fetch(item);
        let Ok(Some(path)) = fut.await else {
            TetherApplication::default().toast(&format!("Could not download {}", item.name()));
            return;
        };
        let src = gio::File::for_path(&path);
        match src
            .copy_future(
                &dest,
                gio::FileCopyFlags::OVERWRITE,
                glib::Priority::DEFAULT,
            )
            .0
            .await
        {
            Ok(()) => TetherApplication::default()
                .toast(&format!("Saved {}", util::file_name(&dest.uri()))),
            Err(e) => TetherApplication::default().toast(&format!("Could not save: {e}")),
        }
    }

    fn action_copy(&self) {
        let items = self.selected_items();
        if items.is_empty() {
            return;
        }
        let view = self.clone();
        glib::spawn_future_local(async move {
            let mut files = Vec::new();
            for item in &items {
                if let Ok(Some(p)) = view.fetch(item).await {
                    files.push(p);
                }
            }
            if files.is_empty() {
                TetherApplication::default().toast("Could not download the selection");
                return;
            }
            let Some(display) = gdk::Display::default() else {
                return;
            };
            let clipboard = display.clipboard();
            if files.len() == 1 && !items[0].is_video() {
                match gdk::Texture::from_filename(&files[0]) {
                    Ok(tex) => {
                        // Offer both the image and the file so pasting works in
                        // image editors and file managers alike.
                        let image = gdk::ContentProvider::for_value(&tex.to_value());
                        let list = gdk::FileList::from_array(&[gio::File::for_path(&files[0])]);
                        let file = gdk::ContentProvider::for_value(&list.to_value());
                        clipboard
                            .set_content(Some(&gdk::ContentProvider::new_union(&[image, file])))
                            .ok();
                        TetherApplication::default().toast("Image copied to the clipboard");
                        return;
                    }
                    Err(e) => debug!("cannot decode for clipboard: {e}"),
                }
            }
            let gfiles: Vec<gio::File> = files.iter().map(gio::File::for_path).collect();
            let list = gdk::FileList::from_array(&gfiles);
            clipboard
                .set_content(Some(&gdk::ContentProvider::for_value(&list.to_value())))
                .ok();
            TetherApplication::default().toast(&format!("{} files copied", files.len()));
        });
    }

    fn action_delete(&self) {
        let items = self.selected_items();
        if items.is_empty() {
            return;
        }
        let n = items.len();
        let dialog = adw::AlertDialog::builder()
            .heading(if n == 1 {
                format!("Delete {}?", items[0].name())
            } else {
                format!("Delete {n} items?")
            })
            .body("They are removed from the phone's storage. Android may ask you to confirm on the phone.")
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("delete", "Delete");
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        let view = self.clone();
        dialog.connect_response(Some("delete"), move |_, _| {
            let ids: Vec<String> = items.iter().map(|i| i.id()).collect();
            let backend = TetherApplication::default().backend();
            let dev_id = view.device().id();
            let v = view.clone();
            glib::spawn_future_local(async move {
                match backend.delete_media(&dev_id, &ids).await {
                    Ok(rid) => {
                        v.imp().pending_deletes.borrow_mut().insert(rid);
                    }
                    Err(e) => TetherApplication::default().toast(&format!("Could not delete: {e}")),
                }
            });
        });
        dialog.present(Some(self));
    }

    fn on_media_deleted(
        &self,
        request_id: &str,
        deleted: &[String],
        failed: &[String],
        needs_confirmation: bool,
    ) {
        let imp = self.imp();
        if needs_confirmation {
            imp.banner.set_revealed(true);
            return;
        }
        imp.banner.set_revealed(false);
        imp.pending_deletes.borrow_mut().remove(request_id);
        for id in deleted {
            let item = imp.index.borrow_mut().remove(id);
            if let Some(item) = item {
                if let Some(pos) = self.store().find(&item) {
                    self.store().remove(pos);
                }
            }
        }
        if self.store().n_items() == 0 {
            imp.stack.set_visible_child_name("empty");
        }
        let app = TetherApplication::default();
        match (deleted.len(), failed.len()) {
            (0, 0) => {}
            (d, 0) => app.toast(&format!(
                "Deleted {d} item{}",
                if d == 1 { "" } else { "s" }
            )),
            (0, f) => app.toast(&format!(
                "{f} item{} could not be deleted",
                if f == 1 { "" } else { "s" }
            )),
            (d, f) => app.toast(&format!("Deleted {d}, {f} could not be deleted")),
        }
        self.update_count();
    }
}
