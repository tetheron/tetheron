// SPDX-License-Identifier: GPL-3.0-or-later
//! Photos tab: lazily thumbnailed grid of the phone's camera roll with
//! infinite scroll (`GetMediaItems` + `before_ms`), kind and album filters,
//! selection as in a file manager (Ctrl+click, Shift+click, rubber band,
//! Ctrl+A, the check mark on a tile, long press) or with the selection
//! button, Download / Download to… with progress, cancel and a summary,
//! Open / Save as / Copy / Delete, drag-out as files (fetching the originals
//! on drop) and the two-step delete confirmation.
//!
//! The selection rules and every count text live in `photo_selection.rs`;
//! the download itself is a job of the backend (`backend/save_media.rs`).

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use futures::channel::oneshot;
use futures::StreamExt;
use gtk::{gdk, gio, glib};
use tracing::{debug, warn};

use crate::application::TetherApplication;
use crate::backend::{MediaKind, SaveMediaItem, SaveMediaProgress, SaveMediaResult};
use crate::dialogs::image_viewer;
use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::models::{DeviceObject, MediaItemObject};
use crate::util;
use crate::widgets::file_provider::PathFuture;
use crate::widgets::photo_selection::{self as sel, Click, ClickEffect, SelectionLogic};
use crate::widgets::{DeferredFileProvider, PhotoTile};

/// Items per page.
const PAGE: u32 = 60;
/// Requested thumbnail edge.
const THUMB_PX: u32 = 256;
/// Load the next page when this close (px) to the end.
const LOAD_MORE_PX: f64 = 800.0;
/// "Open" starts one application per item; more than this is a mistake.
const MAX_OPEN: usize = 10;
/// Originals fetched at once for a drag of several items.
const DRAG_FETCHES: usize = 3;
/// A press that moved further than this (px) is not a click.
const CLICK_SLOP: f64 = 8.0;

/// The download job of this view.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Job {
    #[default]
    Idle,
    /// `save_media` was called and has not returned its id yet.
    Starting,
    Running(String),
}

/// A primary press on a tile, until its release.
#[derive(Debug, Clone)]
pub struct Press {
    pos: u32,
    x: f64,
    y: f64,
    click: Click,
    /// From a touchscreen: the press is not claimed, so that scrolling
    /// still works, and the grid's own handling has to be undone.
    touch: bool,
    /// The selection before the press.
    before: gtk::Bitset,
}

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
        /// "All N loaded items are selected" + "Select everything".
        pub select_banner: adw::Banner,
        pub kind_buttons: RefCell<Vec<gtk::ToggleButton>>,
        pub album_dropdown: gtk::DropDown,
        pub albums: RefCell<Vec<String>>,
        pub select_button: gtk::ToggleButton,
        pub refresh_button: gtk::Button,
        pub action_bar: gtk::ActionBar,
        pub count_label: gtk::Label,
        pub menu: OnceCell<gtk::PopoverMenu>,
        pub actions: OnceCell<gio::SimpleActionGroup>,
        pub kind: Cell<MediaKind>,
        pub album: RefCell<String>,
        pub before_ms: Cell<u64>,
        pub more: Cell<bool>,
        pub loading: Cell<bool>,
        pub loaded_once: Cell<bool>,
        pub generation: Cell<u32>,
        /// Selection mode and the Shift+click anchor.
        pub logic: RefCell<SelectionLogic>,
        /// Set while the view changes the selection button itself.
        pub syncing: Cell<bool>,
        /// "Select everything" is loading the rest of the view.
        pub loading_all: Cell<bool>,
        pub press: RefCell<Option<Press>>,
        /// The current press became a drag or a long press: no click.
        pub press_consumed: Cell<bool>,
        pub fetch_waiters: RefCell<HashMap<String, Vec<oneshot::Sender<Option<String>>>>>,
        pub fetch_in_flight: RefCell<HashSet<String>>,
        pub pending_deletes: RefCell<HashSet<String>>,
        /// The item under the open context menu.
        pub context_item: RefCell<Option<MediaItemObject>>,

        // Download progress and summary.
        pub download_revealer: gtk::Revealer,
        pub download_progress: gtk::ProgressBar,
        pub download_label: gtk::Label,
        pub download_cancel: gtk::Button,
        pub download_details: gtk::Button,
        pub download_show: gtk::Button,
        pub download_close: gtk::Button,
        pub job: RefCell<Job>,
        /// Cancel was pressed before the job id was known.
        pub cancel_pending: Cell<bool>,
        pub last_result: RefCell<Option<SaveMediaResult>>,
        /// The items of the current job by id: the daemon reports failures
        /// by id, the list of failures shows names.
        pub job_items: RefCell<HashMap<String, SaveMediaItem>>,
        /// Media id → why its last fetch failed (`MediaFetchFailed`).
        pub fetch_errors: RefCell<HashMap<String, String>>,
        /// Counts summaries, so an old auto-hide timer does not hide a new one.
        pub summary_serial: Cell<u32>,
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
            let b = gtk::ToggleButton::with_label(&kind.label());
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
            .set_model(Some(&gtk::StringList::new(&[&gettext("All albums")])));
        imp.album_dropdown.set_tooltip_text(Some(&gettext("Album")));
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
            .set_tooltip_text(Some(&gettext("Reload the photo index from the phone")));
        let view = self.clone();
        imp.refresh_button.connect_clicked(move |_| view.reload());
        toolbar.append(&imp.refresh_button);

        imp.select_button.set_icon_name("selection-mode-symbolic");
        imp.select_button.add_css_class("flat");
        imp.select_button.set_tooltip_text(Some(&gettext(
            "Select photos (or hold Ctrl or Shift and click, or click the check mark on a photo)",
        )));
        let view = self.clone();
        imp.select_button.connect_toggled(move |b| {
            if !view.imp().syncing.get() {
                view.set_selection_mode(b.is_active());
            }
        });
        toolbar.append(&imp.select_button);
        toolbar_view.add_top_bar(&toolbar);

        // --- Banner + grid -----------------------------------------------------
        imp.banner
            .set_title(&gettext("Confirm the deletion on your phone to finish"));
        imp.banner.set_revealed(false);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&imp.banner);
        imp.select_banner.set_revealed(false);
        let view = self.clone();
        imp.select_banner
            .connect_button_clicked(move |_| view.select_everything());
        content.append(&imp.select_banner);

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
        // Clicks are handled per tile (`attach_tile_controllers`): with
        // single-click activation the grid would select on hover.
        imp.grid.set_single_click_activate(false);
        // Starts in the gaps between tiles and below the last row; a drag
        // that starts on a tile drags the photo out.
        imp.grid.set_enable_rubberband(true);
        imp.grid.add_css_class("photo-grid");
        let view = self.clone();
        // Enter on the focused tile.
        imp.grid.connect_activate(move |_, pos| {
            let effect = if view.selecting() {
                view.imp().logic.borrow_mut().toggled(pos);
                ClickEffect::Toggle(pos)
            } else {
                ClickEffect::Open(pos)
            };
            view.apply_click(effect);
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
            .title(gettext("No photos"))
            .description(gettext(
                "Nothing matches this filter, or the phone has not shared its photo index yet.",
            ))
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

        // --- Download progress and summary ---------------------------------------
        let download_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        download_box.add_css_class("photo-download-bar");
        let download_text = gtk::Box::new(gtk::Orientation::Vertical, 4);
        download_text.set_hexpand(true);
        download_text.set_valign(gtk::Align::Center);
        imp.download_label.set_xalign(0.0);
        imp.download_label.set_wrap(true);
        imp.download_label
            .set_wrap_mode(gtk::pango::WrapMode::WordChar);
        imp.download_label.add_css_class("numeric");
        download_text.append(&imp.download_label);
        download_text.append(&imp.download_progress);
        download_box.append(&download_text);
        for (button, label, tip, cb) in [
            (
                &imp.download_cancel,
                gettext("Cancel"),
                gettext("Stop the download; files that are already downloaded stay"),
                Self::cancel_download as fn(&Self),
            ),
            (
                &imp.download_details,
                gettext("Details"),
                gettext("See which items were not downloaded"),
                Self::show_failed,
            ),
            (
                &imp.download_show,
                gettext("Show in folder"),
                gettext("Open the folder with the downloaded files"),
                Self::show_in_folder,
            ),
        ] {
            button.set_label(&label);
            button.set_tooltip_text(Some(&tip));
            button.set_valign(gtk::Align::Center);
            let view = self.clone();
            button.connect_clicked(move |_| cb(&view));
            download_box.append(button);
        }
        imp.download_close.set_icon_name("window-close-symbolic");
        imp.download_close.add_css_class("flat");
        imp.download_close.set_valign(gtk::Align::Center);
        imp.download_close.set_tooltip_text(Some(&gettext("Close")));
        let view = self.clone();
        imp.download_close
            .connect_clicked(move |_| view.close_summary());
        download_box.append(&imp.download_close);
        imp.download_revealer.set_child(Some(&download_box));
        imp.download_revealer.set_reveal_child(false);
        toolbar_view.add_bottom_bar(&imp.download_revealer);

        // --- Selection action bar ------------------------------------------------
        imp.count_label.add_css_class("heading");
        imp.count_label.set_margin_start(6);
        let actions = gio::SimpleActionGroup::new();
        for (name, cb) in [
            ("open", Self::action_open as fn(&Self)),
            ("download", Self::action_download),
            ("download-to", Self::action_download_to),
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
        imp.actions.set(actions).expect("fresh view");

        let del = gtk::Button::from_icon_name("user-trash-symbolic");
        del.set_action_name(Some("photos.delete"));
        del.add_css_class("destructive-action");
        del.set_tooltip_text(Some(&gettext("Delete from the phone")));
        imp.action_bar.pack_start(&del);
        imp.action_bar.pack_start(&imp.count_label);

        // The primary action has a label; the rest are icons so the bar
        // fits a phone-width window.
        let download_menu = gio::Menu::new();
        download_menu.append(Some(&gettext("Download to…")), Some("photos.download-to"));
        download_menu.append(Some(&gettext("Save as…")), Some("photos.save"));
        let download = adw::SplitButton::builder()
            .label(gettext("Download"))
            .action_name("photos.download")
            .tooltip_text(gettext(
                "Download the originals to the folder for received files",
            ))
            .dropdown_tooltip(gettext("More ways to download"))
            .menu_model(&download_menu)
            .build();
        download.add_css_class("suggested-action");
        imp.action_bar.pack_end(&download);
        for (icon, action, tip) in [
            (
                "edit-copy-symbolic",
                "photos.copy",
                gettext("Copy to the clipboard"),
            ),
            (
                "document-open-symbolic",
                "photos.open",
                gettext("Open with the default application"),
            ),
        ] {
            let b = gtk::Button::from_icon_name(icon);
            b.set_action_name(Some(action));
            b.set_tooltip_text(Some(&tip));
            imp.action_bar.pack_end(&b);
        }
        imp.action_bar.set_revealed(false);
        toolbar_view.add_bottom_bar(&imp.action_bar);

        // Context menu.
        let model = gio::Menu::new();
        model.append(Some(&gettext("Open")), Some("photos.open"));
        model.append(Some(&gettext("Copy")), Some("photos.copy"));
        let saving = gio::Menu::new();
        saving.append(Some(&gettext("Download")), Some("photos.download"));
        saving.append(Some(&gettext("Download to…")), Some("photos.download-to"));
        saving.append(Some(&gettext("Save as…")), Some("photos.save"));
        model.append_section(None, &saving);
        let section = gio::Menu::new();
        section.append(Some(&gettext("Select all")), Some("photos.select-all"));
        model.append_section(None, &section);
        let danger = gio::Menu::new();
        danger.append(Some(&gettext("Delete from phone")), Some("photos.delete"));
        model.append_section(None, &danger);
        let menu = gtk::PopoverMenu::from_model(Some(&model));
        menu.set_parent(&imp.grid);
        menu.set_has_arrow(false);
        let view = self.clone();
        menu.connect_closed(move |_| {
            // The chosen action runs after the popover closes: keep its
            // target until then.
            let view = view.clone();
            glib::idle_add_local_once(move || {
                if !view.imp().menu.get().is_some_and(|m| m.is_visible()) {
                    view.imp().context_item.borrow_mut().take();
                    view.sync_actions();
                }
            });
        });
        imp.menu.set(menu).expect("fresh view");

        let view = self.clone();
        selection.connect_selection_changed(move |_, _, _| view.update_count());

        // Ctrl+A selects all, Escape leaves the selection. Capture phase, so
        // that Ctrl+A goes through `action_select_all` (which knows about
        // pages that are not loaded) and not through the grid's own binding.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let view = self.clone();
        keys.connect_key_pressed(move |_, key, _, state| {
            let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            match key {
                gdk::Key::a | gdk::Key::A if ctrl => {
                    view.action_select_all();
                    glib::Propagation::Stop
                }
                gdk::Key::Escape if view.selecting() => {
                    view.leave_selection();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.add_controller(keys);

        self.set_child(Some(&toolbar_view));
        self.update_count();
    }

    fn attach_tile_controllers(&self, tile: &PhotoTile) {
        // Right click → context menu on that item. The selection is left
        // alone: the menu acts on the selection when the item is part of it,
        // and on the item alone otherwise.
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_SECONDARY);
        let view = self.clone();
        let t = tile.clone();
        click.connect_pressed(move |gesture, _, x, y| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let Some(item) = t.item() else { return };
            let imp = view.imp();
            *imp.context_item.borrow_mut() = Some(item);
            view.sync_actions();
            let Some(menu) = imp.menu.get() else { return };
            if let Some(p) =
                t.compute_point(&imp.grid, &gtk::graphene::Point::new(x as f32, y as f32))
            {
                menu.set_pointing_to(Some(&gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
            }
            menu.popup();
        });
        tile.add_controller(click);

        // Primary click: open, toggle or select a range (`SelectionLogic`).
        // The decision is made on release, so that a press on a selected
        // tile can still start a drag of the whole selection.
        let primary = gtk::GestureClick::new();
        primary.set_button(gdk::BUTTON_PRIMARY);
        primary.set_propagation_phase(gtk::PropagationPhase::Capture);
        let view = self.clone();
        let t = tile.clone();
        primary.connect_pressed(move |gesture, n_press, x, y| {
            let imp = view.imp();
            imp.press_consumed.set(false);
            if n_press != 1 {
                imp.press.borrow_mut().take();
                gesture.set_state(gtk::EventSequenceState::Claimed);
                return;
            }
            let state = gesture.current_event_state();
            let touch = gesture.current_sequence().is_some();
            *imp.press.borrow_mut() = Some(Press {
                pos: t.position(),
                x,
                y,
                click: Click {
                    ctrl: state.contains(gdk::ModifierType::CONTROL_MASK),
                    shift: state.contains(gdk::ModifierType::SHIFT_MASK),
                    on_check: t.check_hit(x, y),
                },
                touch,
                before: view.selection().selection(),
            });
            if !touch {
                // Keeps the grid from replacing the selection on its own.
                gesture.set_state(gtk::EventSequenceState::Claimed);
                // Keyboard focus follows the click (Space, Shift+arrows).
                if let Some(cell) = t.parent() {
                    cell.grab_focus();
                }
            }
        });
        let view = self.clone();
        primary.connect_released(move |gesture, _, x, y| {
            let imp = view.imp();
            let Some(press) = imp.press.borrow_mut().take() else {
                return;
            };
            if press.touch {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                view.restore_selection(&press.before);
            }
            let moved = (x - press.x).abs() > CLICK_SLOP || (y - press.y).abs() > CLICK_SLOP;
            if imp.press_consumed.get() || moved {
                view.update_count();
                return;
            }
            let effect = imp
                .logic
                .borrow_mut()
                .click(press.pos, press.click, press.before.size());
            view.apply_click(effect);
            view.update_count();
        });
        let view = self.clone();
        primary.connect_cancel(move |_, _| {
            // Scrolling or a drag took over.
            let press = view.imp().press.borrow_mut().take();
            if let Some(press) = press {
                if press.touch {
                    view.restore_selection(&press.before);
                }
                view.update_count();
            }
        });
        tile.add_controller(primary.clone());

        // Touch: a long press selects, as in phone galleries.
        let long_press = gtk::GestureLongPress::new();
        long_press.set_touch_only(true);
        long_press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let view = self.clone();
        let t = tile.clone();
        long_press.connect_pressed(move |gesture, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let imp = view.imp();
            imp.press_consumed.set(true);
            let before = imp.press.borrow().as_ref().map(|p| p.before.clone());
            if let Some(before) = before {
                view.restore_selection(&before);
            }
            let pos = t.position();
            imp.logic.borrow_mut().toggled(pos);
            view.apply_click(ClickEffect::Toggle(pos));
            if let Some(press) = imp.press.borrow_mut().as_mut() {
                press.before = view.selection().selection();
            }
            view.update_count();
        });
        tile.add_controller(long_press.clone());
        long_press.group_with(&primary);

        // Drag out as files: the whole selection when the tile is part of
        // it, the tile alone otherwise.
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::COPY);
        // Same phase as the click: a claimed press does not travel on to
        // the bubble phase.
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let view = self.clone();
        let t = tile.clone();
        drag.connect_prepare(move |source, _, _| {
            let item = t.item()?;
            if let Some(p) = t.paintable() {
                source.set_icon(Some(&p), 32, 32);
            }
            let items = if view.selection().is_selected(t.position()) {
                view.selected_items()
            } else {
                vec![item]
            };
            debug!(items = items.len(), "drag out of the photo grid");
            Some(view.content_for(items))
        });
        let view = self.clone();
        drag.connect_drag_begin(move |_, _| view.imp().press_consumed.set(true));
        tile.add_controller(drag.clone());
        // One group: the click's claim must not deny the drag.
        drag.group_with(&primary);
    }

    /// Put the selection back to `before` (the grid's own click handling
    /// may have changed it during a touch).
    fn restore_selection(&self, before: &gtk::Bitset) {
        let selection = self.selection();
        if selection.selection() != *before {
            let n = self.store().n_items();
            if n > 0 {
                selection.set_selection(before, &gtk::Bitset::new_range(0, n));
            }
        }
    }

    fn apply_click(&self, effect: ClickEffect) {
        let selection = self.selection();
        match effect {
            ClickEffect::Open(pos) => {
                if let Some(item) = self.store().item(pos).and_downcast::<MediaItemObject>() {
                    self.open_items(vec![item]);
                }
            }
            ClickEffect::Toggle(pos) => {
                if selection.is_selected(pos) {
                    selection.unselect_item(pos);
                } else {
                    selection.select_item(pos, false);
                }
            }
            ClickEffect::SelectRange { first, last } => {
                selection.select_range(first, last - first + 1, false);
            }
        }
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
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_media_fetch_failed(move |_, id, error| {
                if let Some(v) = weak.upgrade() {
                    v.imp()
                        .fetch_errors
                        .borrow_mut()
                        .insert(id.to_owned(), error.to_owned());
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_save_media_progress(move |_, progress| {
                if let Some(v) = weak.upgrade() {
                    v.on_save_progress(progress);
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_save_media_finished(move |_, result| {
                if let Some(v) = weak.upgrade() {
                    v.on_save_finished(result);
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
        imp.loading_all.set(false);
        imp.select_banner.set_revealed(false);
        imp.logic.borrow_mut().reset_anchor();
        imp.context_item.borrow_mut().take();
        self.store().remove_all();
        imp.index.borrow_mut().clear();
        imp.stack.set_visible_child_name("loading");
        self.update_count();
        self.load_more();
    }

    fn load_more(&self) {
        let imp = self.imp();
        if imp.loading.get() || !imp.more.get() || !imp.loaded_once.get() {
            return;
        }
        let view = self.clone();
        glib::spawn_future_local(async move { view.load_page().await });
    }

    /// Load the next page of the current filter. Does nothing while another
    /// page is loading or when there is no more.
    async fn load_page(&self) {
        let imp = self.imp();
        if imp.loading.get() || !imp.more.get() || !imp.loaded_once.get() {
            return;
        }
        let dev = self.device();
        if !dev.has_capability("photos") {
            imp.more.set(false);
            imp.stack.set_visible_child_name("empty");
            return;
        }
        imp.loading.set(true);
        let gen = imp.generation.get();
        let kind = imp.kind.get();
        let album = imp.album.borrow().clone();
        let before = imp.before_ms.get();
        let backend = TetherApplication::default().backend();
        let result = backend
            .get_media_items(&dev.id(), kind, PAGE, before, &album)
            .await;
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
                self.store().extend_from_slice(&added);
                imp.stack
                    .set_visible_child_name(if self.store().n_items() == 0 {
                        "empty"
                    } else {
                        "grid"
                    });
            }
            Err(e) => {
                imp.more.set(false);
                if self.store().n_items() == 0 {
                    imp.stack.set_visible_child_name("empty");
                }
                TetherApplication::default().toast(&gettext_f(
                    "Could not load photos: {error}",
                    &[("error", &e)],
                ));
            }
        }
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
                    let mut labels = vec![gettext("All albums")];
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
        if !path.is_empty() {
            imp.fetch_errors.borrow_mut().remove(id);
        }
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

    /// Fetch several originals, a few at a time.
    fn fetch_many(&self, items: Vec<MediaItemObject>) -> Vec<PathFuture> {
        let (senders, futures): (Vec<_>, Vec<_>) = items
            .iter()
            .map(|_| DeferredFileProvider::channel())
            .unzip();
        let view = self.clone();
        glib::spawn_future_local(async move {
            futures::stream::iter(items.into_iter().zip(senders))
                .for_each_concurrent(DRAG_FETCHES, |(item, tx)| {
                    let fut = view.fetch(&item);
                    async move {
                        let _ = tx.send(fut.await.ok().flatten());
                    }
                })
                .await;
        });
        futures
    }

    /// Drag content: the file list when every original is cached, otherwise
    /// a provider that fetches them once the drag is dropped.
    fn content_for(&self, items: Vec<MediaItemObject>) -> gdk::ContentProvider {
        let cached: Vec<gio::File> = items
            .iter()
            .filter_map(|i| i.fetched_path())
            .map(gio::File::for_path)
            .collect();
        if cached.len() == items.len() {
            let list = gdk::FileList::from_array(&cached);
            return gdk::ContentProvider::for_value(&list.to_value());
        }
        let view = self.clone();
        DeferredFileProvider::new(move || view.fetch_many(items)).upcast()
    }

    // ---------------------------------------------------------------------
    // Selection
    // ---------------------------------------------------------------------

    /// The selection button was switched by the user.
    fn set_selection_mode(&self, on: bool) {
        if on {
            self.imp().logic.borrow_mut().set_explicit(true);
            self.update_count();
        } else {
            self.leave_selection();
        }
    }

    /// Escape, or the selection button switched off: nothing selected, and
    /// clicks open photos again.
    fn leave_selection(&self) {
        let imp = self.imp();
        imp.logic.borrow_mut().set_explicit(false);
        imp.loading_all.set(false);
        imp.select_banner.set_revealed(false);
        self.selection().unselect_all();
        self.update_count();
    }

    fn selecting(&self) -> bool {
        self.imp()
            .logic
            .borrow()
            .selecting(self.selection().selection().size())
    }

    fn selected_positions(&self) -> Vec<u32> {
        let bitset = self.selection().selection();
        match gtk::BitsetIter::init_first(&bitset) {
            Some((iter, first)) => std::iter::once(first).chain(iter).collect(),
            None => Vec::new(),
        }
    }

    fn items_at(&self, positions: &[u32]) -> Vec<MediaItemObject> {
        positions
            .iter()
            .filter_map(|pos| self.store().item(*pos).and_downcast::<MediaItemObject>())
            .collect()
    }

    /// Selected items in list order.
    fn selected_items(&self) -> Vec<MediaItemObject> {
        self.items_at(&self.selected_positions())
    }

    /// Positions an action applies to: the item under the context menu when
    /// it is not selected, the selection otherwise.
    fn target_positions(&self) -> Vec<u32> {
        let context = self.imp().context_item.borrow().clone();
        let context = context.and_then(|item| self.store().find(&item));
        sel::action_targets(&self.selected_positions(), context)
    }

    fn target_items(&self) -> Vec<MediaItemObject> {
        self.items_at(&self.target_positions())
    }

    fn target_count(&self) -> usize {
        self.target_positions().len()
    }

    /// Bring the selection button, the bar, the count and the actions in
    /// line with the selection.
    fn update_count(&self) {
        let imp = self.imp();
        // During a touch the grid selects on its own; wait for the release.
        if imp.press.borrow().as_ref().is_some_and(|p| p.touch) {
            return;
        }
        let n = self.selection().selection().size();
        let selecting = imp.logic.borrow().selecting(n);
        if selecting {
            imp.grid.add_css_class("selection-mode");
        } else {
            imp.grid.remove_css_class("selection-mode");
        }
        if imp.select_button.is_active() != selecting {
            imp.syncing.set(true);
            imp.select_button.set_active(selecting);
            imp.syncing.set(false);
        }
        imp.action_bar.set_revealed(n > 0);
        imp.count_label.set_text(&sel::selected_text(n));
        if !imp.loading_all.get() && n < u64::from(self.store().n_items()) {
            imp.select_banner.set_revealed(false);
        }
        self.sync_actions();
    }

    /// Enable the actions that make sense for the current targets.
    fn sync_actions(&self) {
        let imp = self.imp();
        let Some(actions) = imp.actions.get() else {
            return;
        };
        let n = self.target_count();
        let idle = *imp.job.borrow() == Job::Idle;
        let set = |name: &str, enabled: bool| {
            if let Some(a) = actions
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                a.set_enabled(enabled);
            }
        };
        set("open", (1..=MAX_OPEN).contains(&n));
        set("save", n == 1);
        set("copy", n > 0);
        set("delete", n > 0);
        set("download", n > 0 && idle);
        set("download-to", n > 0 && idle);
    }

    /// Ctrl+A and "Select all": everything that is loaded, and an offer to
    /// take the rest of the view when the phone has more.
    fn action_select_all(&self) {
        let imp = self.imp();
        let loaded = self.store().n_items();
        if loaded == 0 {
            return;
        }
        imp.context_item.borrow_mut().take();
        imp.logic.borrow_mut().set_explicit(true);
        self.selection().select_all();
        self.update_count();
        if imp.more.get() {
            imp.select_banner
                .set_title(&sel::all_loaded_selected_text(loaded));
            imp.select_banner
                .set_button_label(Some(&gettext("Select everything")));
            imp.select_banner.set_revealed(true);
        }
    }

    /// "Select everything": load the rest of this filter and album, then
    /// select it all.
    fn select_everything(&self) {
        let imp = self.imp();
        if imp.loading_all.replace(true) {
            return;
        }
        imp.select_banner.set_button_label(None);
        let gen = imp.generation.get();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let imp = view.imp();
            while imp.generation.get() == gen && imp.loading_all.get() && imp.more.get() {
                imp.select_banner
                    .set_title(&sel::loading_everything_text(view.store().n_items()));
                if imp.loading.get() {
                    // A page is on its way already.
                    glib::timeout_future(Duration::from_millis(40)).await;
                } else {
                    view.load_page().await;
                }
            }
            if imp.generation.get() != gen || !imp.loading_all.replace(false) {
                return; // reloaded, or the user left the selection
            }
            imp.select_banner.set_revealed(false);
            if imp.more.get() {
                // Loading stopped with an error (already reported).
                return;
            }
            view.selection().select_all();
            view.update_count();
            TetherApplication::default()
                .toast(&sel::everything_selected_text(view.store().n_items()));
        });
    }

    // ---------------------------------------------------------------------
    // Actions
    // ---------------------------------------------------------------------

    fn action_open(&self) {
        let items = self.target_items();
        if items.len() <= MAX_OPEN {
            self.open_items(items);
        }
    }

    fn open_items(&self, items: Vec<MediaItemObject>) {
        for item in items {
            let fut = self.fetch(&item);
            let view = self.clone();
            glib::spawn_future_local(async move {
                match fut.await {
                    Ok(Some(path)) => image_viewer::open_with_default_app(&path),
                    _ => TetherApplication::default().toast(&view.fetch_failed_text(&item)),
                }
            });
        }
    }

    /// Toast for an original that did not arrive, with the daemon's reason
    /// when it gave one.
    fn fetch_failed_text(&self, item: &MediaItemObject) -> String {
        let name = item.name();
        match self.imp().fetch_errors.borrow().get(&item.id()) {
            // Translators: {name} is the file name of a photo or video,
            // {reason} is why it could not be downloaded.
            Some(reason) if !reason.is_empty() => gettext_f(
                "Could not download {name} from the phone: {reason}",
                &[("name", &name), ("reason", &reason)],
            ),
            // Translators: {name} is the file name of a photo or video.
            _ => gettext_f(
                "Could not download {name} from the phone",
                &[("name", &name)],
            ),
        }
    }

    /// "Save as…" for one item: choose the name and place.
    fn action_save(&self) {
        let items = self.target_items();
        let [item] = items.as_slice() else {
            return;
        };
        let item = item.clone();
        let root = self.root().and_downcast::<gtk::Window>();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let dialog = gtk::FileDialog::builder()
                .title(gettext("Save photo as"))
                .initial_name(item.name())
                .modal(true)
                .build();
            // The dialog itself asks before it replaces a file.
            let dest = match dialog.save_future(root.as_ref()).await {
                Ok(d) => d,
                Err(_) => return,
            };
            view.copy_to(&item, dest).await;
        });
    }

    async fn copy_to(&self, item: &MediaItemObject, dest: gio::File) {
        let fut = self.fetch(item);
        let Ok(Some(path)) = fut.await else {
            TetherApplication::default().toast(&self.fetch_failed_text(item));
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
            Ok(()) => {
                let name = util::file_name(&dest.uri());
                // Translators: {name} is the name of the file a photo was
                // saved as.
                TetherApplication::default().toast(&gettext_f("Saved {name}", &[("name", &name)]));
            }
            Err(e) => TetherApplication::default()
                .toast(&gettext_f("Could not save: {error}", &[("error", &e)])),
        }
    }

    // ---------------------------------------------------------------------
    // Download (many items into a folder)
    // ---------------------------------------------------------------------

    /// The folder "Download" uses: where the daemon puts received files.
    fn download_folder(&self) -> String {
        let daemon_dir = TetherApplication::default()
            .daemon_info()
            .map(|i| i.download_dir)
            .unwrap_or_default();
        sel::default_download_folder(
            &daemon_dir,
            glib::user_special_dir(glib::UserDirectory::Downloads).as_deref(),
        )
    }

    fn action_download(&self) {
        let items = self.target_items();
        if items.is_empty() {
            return;
        }
        let folder = self.download_folder();
        if folder.is_empty() {
            self.action_download_to();
            return;
        }
        self.start_download(Self::save_items(&items), folder);
    }

    fn action_download_to(&self) {
        let items = self.target_items();
        if items.is_empty() {
            return;
        }
        let root = self.root().and_downcast::<gtk::Window>();
        let usual = self.download_folder();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let dialog = gtk::FileDialog::builder()
                // Translators: title of the dialog that asks for the
                // folder to download photos to.
                .title(gettext("Download to"))
                .accept_label(gettext("Download here"))
                .modal(true)
                .build();
            if !usual.is_empty() && std::path::Path::new(&usual).is_dir() {
                dialog.set_initial_folder(Some(&gio::File::for_path(&usual)));
            }
            let Ok(folder) = dialog.select_folder_future(root.as_ref()).await else {
                return;
            };
            match folder.path() {
                Some(path) => view.start_download(
                    Self::save_items(&items),
                    path.to_string_lossy().into_owned(),
                ),
                None => TetherApplication::default().toast(&gettext(
                    "Photos can only be downloaded to a folder on this computer.",
                )),
            }
        });
    }

    fn save_items(items: &[MediaItemObject]) -> Vec<SaveMediaItem> {
        items
            .iter()
            .map(|i| {
                let data = i.item();
                SaveMediaItem {
                    id: data.id,
                    name: data.name,
                    date_ms: data.date_ms,
                }
            })
            .collect()
    }

    fn start_download(&self, items: Vec<SaveMediaItem>, folder: String) {
        let imp = self.imp();
        if *imp.job.borrow() != Job::Idle {
            TetherApplication::default().toast(&gettext("A download is already running."));
            return;
        }
        *imp.job.borrow_mut() = Job::Starting;
        *imp.job_items.borrow_mut() = items.iter().map(|i| (i.id.clone(), i.clone())).collect();
        imp.cancel_pending.set(false);
        imp.last_result.borrow_mut().take();
        imp.summary_serial
            .set(imp.summary_serial.get().wrapping_add(1));
        self.show_progress(&SaveMediaProgress {
            total: items.len() as u32,
            ..Default::default()
        });
        self.sync_actions();

        let backend = TetherApplication::default().backend();
        let dev_id = self.device().id();
        let view = self.clone();
        glib::spawn_future_local(async move {
            match backend.save_media(&dev_id, &items, &folder).await {
                Ok(job_id) => {
                    let imp = view.imp();
                    if *imp.job.borrow() == Job::Starting {
                        *imp.job.borrow_mut() = Job::Running(job_id.clone());
                    }
                    if imp.cancel_pending.replace(false) {
                        view.cancel_job(&job_id);
                    }
                }
                Err(e) => {
                    let imp = view.imp();
                    *imp.job.borrow_mut() = Job::Idle;
                    imp.download_revealer.set_reveal_child(false);
                    view.sync_actions();
                    TetherApplication::default().toast(&gettext_f(
                        "Could not start the download: {error}",
                        &[("error", &e)],
                    ));
                }
            }
        });
    }

    /// Whether an event with this job id is about this view's job. The
    /// first event may arrive before `save_media` has returned the id.
    fn is_our_job(&self, job_id: &str) -> bool {
        let imp = self.imp();
        let state = imp.job.borrow().clone();
        match state {
            Job::Idle => false,
            Job::Starting => {
                *imp.job.borrow_mut() = Job::Running(job_id.to_owned());
                true
            }
            Job::Running(id) => id == job_id,
        }
    }

    fn show_progress(&self, p: &SaveMediaProgress) {
        let imp = self.imp();
        imp.download_progress.set_visible(true);
        imp.download_progress
            .set_fraction(sel::progress_fraction(p));
        let text = sel::progress_text(p);
        imp.download_label.set_text(&text);
        imp.download_label.set_tooltip_text(Some(&text));
        imp.download_cancel.set_visible(true);
        imp.download_cancel.set_sensitive(!imp.cancel_pending.get());
        imp.download_cancel.set_label(&gettext("Cancel"));
        imp.download_details.set_visible(false);
        imp.download_show.set_visible(false);
        imp.download_close.set_visible(false);
        imp.download_revealer.set_reveal_child(true);
    }

    fn on_save_progress(&self, p: &SaveMediaProgress) {
        if !self.is_our_job(&p.job_id) {
            return;
        }
        let imp = self.imp();
        imp.download_progress
            .set_fraction(sel::progress_fraction(p));
        let text = sel::progress_text(p);
        imp.download_label.set_text(&text);
        imp.download_label.set_tooltip_text(Some(&text));
    }

    fn on_save_finished(&self, result: &SaveMediaResult) {
        if !self.is_our_job(&result.job_id) {
            return;
        }
        let imp = self.imp();
        *imp.job.borrow_mut() = Job::Idle;
        imp.cancel_pending.set(false);
        // The daemon names failed items by id only.
        let mut result = result.clone();
        {
            let items = imp.job_items.borrow();
            for f in result.failed.iter_mut().filter(|f| f.name.is_empty()) {
                if let Some(item) = items.get(&f.id) {
                    f.name = item.name.clone();
                    f.date_ms = item.date_ms;
                }
            }
            result.total = result.total.max(items.len() as u32);
        }
        let result = &result;
        let text = sel::summary_text(result, &sel::folder_display_name(&result.folder));
        imp.download_label.set_text(&text);
        imp.download_label.set_tooltip_text(Some(&text));
        imp.download_progress.set_visible(false);
        imp.download_cancel.set_visible(false);
        imp.download_details.set_visible(!result.failed.is_empty());
        imp.download_show.set_visible(!result.saved.is_empty());
        imp.download_close.set_visible(true);
        imp.download_revealer.set_reveal_child(true);
        *imp.last_result.borrow_mut() = Some(result.clone());
        self.sync_actions();

        // A clean result goes away by itself; one with failures stays until
        // it is closed.
        if result.failed.is_empty() {
            let serial = imp.summary_serial.get();
            let weak = self.downgrade();
            glib::timeout_add_seconds_local_once(20, move || {
                if let Some(view) = weak.upgrade() {
                    let imp = view.imp();
                    if imp.summary_serial.get() == serial && *imp.job.borrow() == Job::Idle {
                        imp.download_revealer.set_reveal_child(false);
                    }
                }
            });
        }
    }

    fn cancel_download(&self) {
        let imp = self.imp();
        let state = imp.job.borrow().clone();
        match state {
            Job::Idle => {}
            Job::Starting => {
                imp.cancel_pending.set(true);
                imp.download_cancel.set_sensitive(false);
            }
            Job::Running(id) => self.cancel_job(&id),
        }
    }

    fn cancel_job(&self, job_id: &str) {
        let imp = self.imp();
        imp.download_cancel.set_sensitive(false);
        imp.download_cancel.set_label(&gettext("Cancelling…"));
        let backend = TetherApplication::default().backend();
        let dev_id = self.device().id();
        let job_id = job_id.to_owned();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.cancel_save_media(&dev_id, &job_id).await {
                warn!(job_id, "cancelling the download failed: {e}");
            }
        });
    }

    fn close_summary(&self) {
        let imp = self.imp();
        if *imp.job.borrow() == Job::Idle {
            imp.download_revealer.set_reveal_child(false);
        }
    }

    fn show_in_folder(&self) {
        let Some(result) = self.imp().last_result.borrow().clone() else {
            return;
        };
        // One of the new files, so the file manager shows where they are;
        // the folder itself when no path is known.
        match result.saved.iter().find(|s| !s.path.is_empty()) {
            Some(saved) => image_viewer::open_containing_folder(&saved.path),
            None if !result.folder.is_empty() => {
                image_viewer::open_with_default_app(&result.folder);
            }
            None => {}
        }
    }

    /// The list of what was not downloaded, with "Try again".
    fn show_failed(&self) {
        let Some(result) = self.imp().last_result.borrow().clone() else {
            return;
        };
        if result.failed.is_empty() {
            return;
        }
        let dialog = adw::AlertDialog::builder()
            .heading(sel::failed_heading(result.failed.len()))
            .body(gettext(
                "These items are still on the phone. Nothing was saved for them.",
            ))
            .close_response("close")
            .default_response("retry")
            .build();
        let list = gtk::ListBox::new();
        list.add_css_class("boxed-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        for f in &result.failed {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(if f.name.is_empty() {
                    &f.id
                } else {
                    &f.name
                }))
                .subtitle(glib::markup_escape_text(&f.reason))
                .subtitle_lines(3)
                .build();
            list.append(&row);
        }
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(280)
            .min_content_width(300)
            .child(&list)
            .build();
        dialog.set_extra_child(Some(&scroller));
        dialog.add_response("close", &gettext("Close"));
        dialog.add_response("retry", &gettext("Try again"));
        dialog.set_response_appearance("retry", adw::ResponseAppearance::Suggested);
        let view = self.clone();
        dialog.connect_response(Some("retry"), move |_, _| {
            let items = result
                .failed
                .iter()
                .map(|f| SaveMediaItem {
                    id: f.id.clone(),
                    name: f.name.clone(),
                    date_ms: f.date_ms,
                })
                .collect();
            view.start_download(items, result.folder.clone());
        });
        dialog.present(Some(self));
    }

    fn action_copy(&self) {
        let items = self.target_items();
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
                TetherApplication::default().toast(&gettext("Could not download the selection"));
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
                        TetherApplication::default()
                            .toast(&gettext("Image copied to the clipboard"));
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
            let n = files.len();
            // Translators: toast after photos or videos were copied to the
            // clipboard as files.
            TetherApplication::default().toast(&ngettext_f(
                "{n} file copied",
                "{n} files copied",
                n as u64,
                &[("n", &n)],
            ));
        });
    }

    fn action_delete(&self) {
        let items = self.target_items();
        if items.is_empty() {
            return;
        }
        let n = items.len();
        let dialog = adw::AlertDialog::builder()
            .heading(if n == 1 {
                // Translators: {name} is the file name of a photo or video.
                gettext_f("Delete {name}?", &[("name", &items[0].name())])
            } else {
                // Translators: an item is a photo or a video.
                ngettext_f(
                    "Delete {n} item?",
                    "Delete {n} items?",
                    n as u64,
                    &[("n", &n)],
                )
            })
            .body(gettext(
                "They are removed from the phone's storage. Android may ask you to confirm on the phone.",
            ))
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_response("cancel", &gettext("Cancel"));
        dialog.add_response("delete", &gettext("Delete"));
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
                    Err(e) => TetherApplication::default()
                        .toast(&gettext_f("Could not delete: {error}", &[("error", &e)])),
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
        // Positions moved: a Shift+click range starts afresh.
        imp.logic.borrow_mut().reset_anchor();
        let app = TetherApplication::default();
        match (deleted.len(), failed.len()) {
            (0, 0) => {}
            // Translators: an item is a photo or a video.
            (d, 0) => app.toast(&ngettext_f(
                "Deleted {n} item",
                "Deleted {n} items",
                d as u64,
                &[("n", &d)],
            )),
            (0, f) => app.toast(&ngettext_f(
                "{n} item could not be deleted",
                "{n} items could not be deleted",
                f as u64,
                &[("n", &f)],
            )),
            // Translators: {deleted} and {failed} are numbers of photos
            // and videos. The plural form follows {failed}.
            (d, f) => app.toast(&ngettext_f(
                "Deleted {deleted}, {failed} could not be deleted",
                "Deleted {deleted}, {failed} could not be deleted",
                f as u64,
                &[("deleted", &d), ("failed", &f)],
            )),
        }
        self.update_count();
    }
}
