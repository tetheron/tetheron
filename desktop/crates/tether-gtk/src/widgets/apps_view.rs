// SPDX-License-Identifier: GPL-3.0-or-later
//! `AppsView`: the Apps tab of a phone (Milestone 4.2). A searchable grid of
//! the phone's launchable apps (`GetApps`): pinned ones first, then recently
//! opened ones, then the rest by name; preinstalled apps behind a toggle.
//! Clicking a tile opens the app in its own window; the context menu offers
//! "Open on the phone screen" (`StartApp`) and "Pin to desktop" / "Unpin".
//!
//! The list needs only the `apps` capability. Opening an app in a window
//! needs the phone screen to be set up and ready (`display.new`); a banner
//! says so and leads to the set-up.

use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gio, glib};
use tracing::warn;

use crate::application::TetherApplication;
use crate::backend::apps::{app_window_block, can_start_app, launcher_order, AppWindowBlock};
use crate::backend::AppInfo;
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;

/// Edge length of a tile's icon in logical pixels.
const ICON_SIZE: i32 = 56;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct AppsView {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub banner: adw::Banner,
        pub search: gtk::SearchEntry,
        pub system: gtk::ToggleButton,
        pub stack: gtk::Stack,
        pub flow: gtk::FlowBox,
        pub empty: adw::StatusPage,
        pub error: adw::StatusPage,
        pub start_action: OnceCell<gio::SimpleAction>,
        pub apps: RefCell<Vec<AppInfo>>,
        /// What the grid shows: `(app, pinned, its icon widget)` in order.
        pub tiles: RefCell<Vec<(AppInfo, bool, gtk::Image)>>,
        /// `GetApps` answered at least once.
        pub loaded: Cell<bool>,
        pub loading: Cell<bool>,
        /// The list changed while a fetch was running.
        pub stale: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AppsView {
        const NAME: &'static str = "TetherAppsView";
        type Type = super::AppsView;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for AppsView {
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
        }
    }
    impl WidgetImpl for AppsView {}
    impl BinImpl for AppsView {}
}

glib::wrapper! {
    pub struct AppsView(ObjectSubclass<imp::AppsView>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl AppsView {
    pub fn new(device: &DeviceObject) -> Self {
        let view: Self = glib::Object::new();
        let imp = view.imp();
        imp.device.set(device.clone()).expect("fresh view");
        imp.system
            .set_active(TetherApplication::default().config().apps_show_system);

        // The list or an icon changed, an app was opened or (un)pinned.
        let weak = view.downgrade();
        let id = device.connect_apps_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                if v.imp().loaded.get() || v.is_mapped() {
                    v.reload();
                }
            }
        });
        imp.handlers.borrow_mut().push(id);
        let weak = view.downgrade();
        let id = device.connect_enhanced_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                v.refresh_state();
            }
        });
        imp.handlers.borrow_mut().push(id);
        let weak = view.downgrade();
        let id = device.connect_notify_local(Some("connected"), move |dev, _| {
            if let Some(v) = weak.upgrade() {
                v.refresh_state();
                // A phone that just connected may have a newer list.
                if dev.connected() && v.is_mapped() {
                    v.reload();
                }
            }
        });
        imp.handlers.borrow_mut().push(id);
        view.refresh_state();
        view
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);

        imp.banner.set_button_label(Some(&gettext("Set up")));
        let view = self.clone();
        imp.banner.connect_button_clicked(move |_| {
            TetherApplication::default().show_enhanced_setup(&view.device());
        });
        root.append(&imp.banner);

        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        toolbar.set_margin_start(10);
        toolbar.set_margin_end(10);
        toolbar.set_margin_top(6);
        toolbar.set_margin_bottom(6);
        imp.search.set_hexpand(true);
        imp.search
            .set_placeholder_text(Some(&gettext("Search apps")));
        let view = self.clone();
        imp.search.connect_search_changed(move |_| view.rebuild());
        // Enter opens the first match.
        let view = self.clone();
        imp.search.connect_activate(move |_| {
            let first = view.visible_apps().first().cloned();
            if let Some(info) = first {
                TetherApplication::default().open_app(&view.device(), &info);
            }
        });
        toolbar.append(&imp.search);
        imp.system.set_label(&gettext("System apps"));
        imp.system.set_tooltip_text(Some(&gettext(
            "Also show the apps that came with the phone",
        )));
        let view = self.clone();
        imp.system.connect_toggled(move |b| {
            let on = b.is_active();
            let app = TetherApplication::default();
            if app.config().apps_show_system != on {
                app.update_config(|c| c.apps_show_system = on);
            }
            view.rebuild();
        });
        toolbar.append(&imp.system);
        root.append(&toolbar);

        // Loading.
        let spinner = gtk::Spinner::new();
        spinner.set_size_request(32, 32);
        spinner.set_spinning(true);
        spinner.set_halign(gtk::Align::Center);
        spinner.set_valign(gtk::Align::Center);
        imp.stack.add_named(&spinner, Some("loading"));

        // Grid.
        imp.flow.set_selection_mode(gtk::SelectionMode::None);
        imp.flow.set_homogeneous(true);
        imp.flow.set_min_children_per_line(2);
        imp.flow.set_max_children_per_line(16);
        imp.flow.set_column_spacing(4);
        imp.flow.set_row_spacing(4);
        imp.flow.set_valign(gtk::Align::Start);
        imp.flow.set_margin_start(12);
        imp.flow.set_margin_end(12);
        imp.flow.set_margin_top(6);
        imp.flow.set_margin_bottom(18);
        imp.flow.add_css_class("apps-grid");
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&imp.flow)
            .build();
        imp.stack.add_named(&scroller, Some("grid"));

        imp.empty.set_icon_name(Some("view-app-grid-symbolic"));
        imp.stack.add_named(&imp.empty, Some("empty"));

        imp.error.set_icon_name(Some("dialog-warning-symbolic"));
        imp.error
            .set_title(&gettext("The app list could not be loaded"));
        let retry = gtk::Button::with_label(&gettext("Try again"));
        retry.add_css_class("pill");
        retry.set_halign(gtk::Align::Center);
        let view = self.clone();
        retry.connect_clicked(move |_| view.reload());
        imp.error.set_child(Some(&retry));
        imp.stack.add_named(&imp.error, Some("error"));

        imp.stack.set_vexpand(true);
        imp.stack.set_visible_child_name("loading");
        root.append(&imp.stack);
        self.set_child(Some(&root));
        self.setup_actions();
    }

    /// Context-menu actions; the parameter is the package.
    fn setup_actions(&self) {
        let group = gio::SimpleActionGroup::new();
        let add = |name: &str, f: fn(&Self, &AppInfo)| {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let weak = self.downgrade();
            action.connect_activate(move |_, param| {
                let Some(v) = weak.upgrade() else { return };
                let Some(package) = param.and_then(|p| p.get::<String>()) else {
                    return;
                };
                let info = v
                    .imp()
                    .apps
                    .borrow()
                    .iter()
                    .find(|a| a.package == package)
                    .cloned();
                if let Some(info) = info {
                    f(&v, &info);
                }
            });
            group.add_action(&action);
            action
        };
        add("open", |v, info| {
            TetherApplication::default().open_app(&v.device(), info);
        });
        let start = add("start", |v, info| {
            TetherApplication::default().start_app_on_phone(&v.device(), info);
        });
        let _ = self.imp().start_action.set(start);
        add("pin", |v, info| {
            TetherApplication::default().set_app_pinned(&v.device(), info, true);
        });
        add("unpin", |v, info| {
            TetherApplication::default().set_app_pinned(&v.device(), info, false);
        });
        self.insert_action_group("apps", Some(&group));
    }

    /// The tab became visible.
    pub fn shown(&self) {
        if !self.imp().loaded.get() {
            self.reload();
        }
    }

    /// Banner and action state from the phone-screen state.
    fn refresh_state(&self) {
        let imp = self.imp();
        let d = self.device().snapshot();
        match app_window_block(&d) {
            Ok(()) => imp.banner.set_revealed(false),
            Err(block) => {
                imp.banner.set_title(&block.text());
                imp.banner.set_button_label(
                    (block == AppWindowBlock::NeedsSetUp)
                        .then(|| gettext("Set up"))
                        .as_deref(),
                );
                imp.banner.set_revealed(true);
            }
        }
        if let Some(a) = imp.start_action.get() {
            a.set_enabled(can_start_app(&d));
        }
    }

    /// `GetApps()`.
    fn reload(&self) {
        let imp = self.imp();
        if imp.loading.replace(true) {
            imp.stale.set(true);
            return;
        }
        if !imp.loaded.get() {
            imp.stack.set_visible_child_name("loading");
        }
        let backend = TetherApplication::default().backend();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let result = backend.get_apps(&view.device().id()).await;
            let imp = view.imp();
            imp.loading.set(false);
            match result {
                Ok(list) => {
                    *imp.apps.borrow_mut() = list;
                    imp.loaded.set(true);
                    view.rebuild();
                }
                Err(e) => {
                    warn!(device = %view.device().id(), "GetApps failed: {e}");
                    // Keep showing a list we already have.
                    if !imp.loaded.get() {
                        imp.error
                            .set_description(Some(&glib::markup_escape_text(&e.to_string())));
                        imp.stack.set_visible_child_name("error");
                    }
                }
            }
            if imp.stale.replace(false) {
                view.reload();
            }
        });
    }

    /// The apps the grid shows right now, in order.
    fn visible_apps(&self) -> Vec<AppInfo> {
        let imp = self.imp();
        let app = TetherApplication::default();
        let dev = self.device();
        let pinned = app.pinned_apps(&dev);
        let recents = app
            .config()
            .app_recents
            .get(&dev.id())
            .cloned()
            .unwrap_or_default();
        launcher_order(
            &imp.apps.borrow(),
            &imp.search.text(),
            imp.system.is_active(),
            &pinned,
            &recents,
        )
        .into_iter()
        .cloned()
        .collect()
    }

    fn rebuild(&self) {
        let imp = self.imp();
        if !imp.loaded.get() {
            return;
        }
        let apps = self.visible_apps();
        let pinned = TetherApplication::default().pinned_apps(&self.device());
        // Icons trickle in after the list (`AppsChanged` every few icons):
        // when nothing but icons changed, swap them in place so the grid
        // neither flickers nor loses its scroll position.
        let same_layout = {
            let tiles = imp.tiles.borrow();
            tiles.len() == apps.len()
                && tiles.iter().zip(&apps).all(|((old, was_pinned, _), new)| {
                    old.package == new.package
                        && old.label == new.label
                        && *was_pinned == pinned.contains(&new.package)
                })
        };
        if same_layout && !apps.is_empty() {
            for ((old, _, image), new) in imp.tiles.borrow_mut().iter_mut().zip(&apps) {
                if old.icon != new.icon {
                    set_icon(image, &new.icon);
                    old.icon = new.icon.clone();
                }
            }
            imp.stack.set_visible_child_name("grid");
            return;
        }
        while let Some(child) = imp.flow.first_child() {
            imp.flow.remove(&child);
        }
        imp.tiles.borrow_mut().clear();
        for info in &apps {
            let is_pinned = pinned.contains(&info.package);
            let (tile, image) = self.make_tile(info, is_pinned);
            imp.tiles
                .borrow_mut()
                .push((info.clone(), is_pinned, image));
            imp.flow.insert(&tile, -1);
            // The button inside is the focus stop, not the wrapper.
            if let Some(wrapper) = tile.parent() {
                wrapper.set_focusable(false);
            }
        }
        if !apps.is_empty() {
            imp.stack.set_visible_child_name("grid");
            return;
        }
        let query = imp.search.text();
        let query = query.trim();
        if imp.apps.borrow().is_empty() {
            imp.empty.set_title(&gettext("No apps"));
            imp.empty.set_description(Some(&gettext(
                "The phone has not sent its list of apps yet. It arrives when the phone is \
                 connected.",
            )));
        } else if query.is_empty() {
            imp.empty.set_title(&gettext("Only system apps"));
            imp.empty
                .set_description(Some(&gettext("Turn on “System apps” to see them.")));
        } else {
            imp.empty.set_title(&gettext("No apps found"));
            // Translators: {query} is what the user typed in the search field.
            let text = gettext_f(
                "Nothing on the phone matches “{query}”.",
                &[("query", &query)],
            );
            imp.empty
                .set_description(Some(&glib::markup_escape_text(&text)));
        }
        imp.stack.set_visible_child_name("empty");
    }

    fn make_tile(&self, info: &AppInfo, pinned: bool) -> (gtk::Button, gtk::Image) {
        let icon = gtk::Image::new();
        icon.set_pixel_size(ICON_SIZE);
        set_icon(&icon, &info.icon);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&icon));
        overlay.set_halign(gtk::Align::Center);
        if pinned {
            let pin = gtk::Image::from_icon_name("view-pin-symbolic");
            pin.set_pixel_size(14);
            pin.add_css_class("app-pin");
            pin.set_halign(gtk::Align::End);
            pin.set_valign(gtk::Align::Start);
            // Translators: tooltip of the pin mark on a phone app that the user
            // pinned to the app menu of the computer.
            pin.set_tooltip_text(Some(&gettext("In this computer's app menu")));
            overlay.add_overlay(&pin);
        }
        let label = gtk::Label::new(Some(info.title()));
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_lines(2);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_justify(gtk::Justification::Center);
        label.set_max_width_chars(12);
        label.set_width_chars(10);
        label.add_css_class("caption");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.append(&overlay);
        content.append(&label);

        let tile = gtk::Button::new();
        tile.set_child(Some(&content));
        tile.add_css_class("flat");
        tile.add_css_class("app-tile");
        tile.set_tooltip_text(Some(&format!("{}\n{}", info.title(), info.package)));
        let view = self.clone();
        let open = info.clone();
        tile.connect_clicked(move |_| {
            TetherApplication::default().open_app(&view.device(), &open);
        });

        // Context menu: right click, long press, Menu key / Shift+F10.
        let secondary = gtk::GestureClick::new();
        secondary.set_button(gdk::BUTTON_SECONDARY);
        let view = self.clone();
        let package = info.package.clone();
        secondary.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let Some(widget) = gesture.widget() {
                view.show_menu(&widget, &package, pinned);
            }
        });
        tile.add_controller(secondary);
        let long_press = gtk::GestureLongPress::new();
        long_press.set_touch_only(true);
        let view = self.clone();
        let package = info.package.clone();
        long_press.connect_pressed(move |gesture, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let Some(widget) = gesture.widget() {
                view.show_menu(&widget, &package, pinned);
            }
        });
        tile.add_controller(long_press);
        let keys = gtk::EventControllerKey::new();
        let view = self.clone();
        let package = info.package.clone();
        keys.connect_key_pressed(move |ctrl, key, _, state| {
            let menu_key = key == gdk::Key::Menu
                || (key == gdk::Key::F10 && state.contains(gdk::ModifierType::SHIFT_MASK));
            match ctrl.widget() {
                Some(widget) if menu_key => {
                    view.show_menu(&widget, &package, pinned);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        tile.add_controller(keys);
        (tile, icon)
    }

    fn show_menu(&self, tile: &gtk::Widget, package: &str, pinned: bool) {
        let item = |label: &str, action: &str| {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some(action), Some(&package.to_variant()));
            item
        };
        let menu = gio::Menu::new();
        let section = gio::Menu::new();
        section.append_item(&item(&gettext("Open in a window"), "apps.open"));
        section.append_item(&item(&gettext("Open on the phone screen"), "apps.start"));
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        if pinned {
            section.append_item(&item(&gettext("Unpin"), "apps.unpin"));
        } else {
            section.append_item(&item(&gettext("Pin to desktop"), "apps.pin"));
        }
        menu.append_section(None, &section);
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_parent(tile);
        popover.set_has_arrow(true);
        popover.connect_closed(|p| {
            // After the action ran (it is dispatched on close).
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        popover.popup();
    }
}

/// Show the app's icon file, or a generic icon until it has been fetched.
fn set_icon(image: &gtk::Image, path: &str) {
    if path.is_empty() {
        image.set_icon_name(Some("application-x-executable"));
    } else {
        image.set_from_file(Some(path));
    }
}
