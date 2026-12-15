// SPDX-License-Identifier: GPL-3.0-or-later
//! `EnhancedStatusRow`: the "Phone screen" row on the device page. Shows
//! `EnhancedState` in plain words with the action that fits it: *Set up*
//! (the wizard), *Turn on* (`EnableWirelessDebugging`), *Try again*
//! (`RestartHelper`) or *Open* (the mirror window), plus a small menu once
//! the phone is linked (permissions, set up again, restart).

use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

use crate::application::TetherApplication;
use crate::backend::enhance::{enhanced_status, EnhancedAction};
use crate::backend::{EnhancedCaps, EnhancedState};
use crate::enhance::WizardStart;
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct EnhancedStatusRow {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub icon: gtk::Image,
        pub spinner: gtk::Spinner,
        pub action: gtk::Button,
        pub menu: gtk::MenuButton,
        pub permissions: OnceCell<gio::SimpleAction>,
        pub restart: OnceCell<gio::SimpleAction>,
        pub current: Cell<Option<EnhancedAction>>,
        /// A `Turn on` / `Try again` call is in flight.
        pub running: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EnhancedStatusRow {
        const NAME: &'static str = "TetherEnhancedStatusRow";
        type Type = super::EnhancedStatusRow;
        type ParentType = adw::ActionRow;
    }

    impl ObjectImpl for EnhancedStatusRow {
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
    impl WidgetImpl for EnhancedStatusRow {}
    impl ListBoxRowImpl for EnhancedStatusRow {}
    impl PreferencesRowImpl for EnhancedStatusRow {}
    impl ActionRowImpl for EnhancedStatusRow {}
}

glib::wrapper! {
    pub struct EnhancedStatusRow(ObjectSubclass<imp::EnhancedStatusRow>)
        @extends adw::ActionRow, adw::PreferencesRow, gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl EnhancedStatusRow {
    pub fn new(device: &DeviceObject) -> Self {
        let row: Self = glib::Object::new();
        row.imp().device.set(device.clone()).expect("fresh row");
        let weak = row.downgrade();
        let id = device.connect_enhanced_changed(move |_| {
            if let Some(r) = weak.upgrade() {
                r.refresh();
            }
        });
        row.imp().handlers.borrow_mut().push(id);
        let weak = row.downgrade();
        let id = device.connect_notify_local(Some("connected"), move |_, _| {
            if let Some(r) = weak.upgrade() {
                r.refresh();
            }
        });
        row.imp().handlers.borrow_mut().push(id);
        row.refresh();
        row
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.add_css_class("enhanced-status-row");
        // No line limit: the explanations must stay readable in narrow layouts.
        self.set_subtitle_lines(0);
        imp.icon.set_pixel_size(24);
        imp.icon.add_css_class("enhanced-status-icon");
        self.add_prefix(&imp.icon);

        imp.spinner.set_visible(false);
        imp.spinner.set_valign(gtk::Align::Center);
        self.add_suffix(&imp.spinner);

        imp.action.add_css_class("pill");
        imp.action.add_css_class("small-pill");
        imp.action.set_valign(gtk::Align::Center);
        let row = self.clone();
        imp.action.connect_clicked(move |_| row.activate_current());
        self.add_suffix(&imp.action);

        let menu = gio::Menu::new();
        menu.append(Some(&gettext("Permissions…")), Some("enhanced.permissions"));
        menu.append(Some(&gettext("Set up again…")), Some("enhanced.setup"));
        // Translators: menu entry: restart the phone-screen helper on the phone.
        menu.append(Some(&gettext("Restart")), Some("enhanced.restart"));
        imp.menu.set_icon_name("view-more-symbolic");
        // Translators: tooltip of a menu button with further actions.
        imp.menu.set_tooltip_text(Some(&gettext("More")));
        imp.menu.set_valign(gtk::Align::Center);
        imp.menu.add_css_class("flat");
        imp.menu.set_menu_model(Some(&menu));
        self.add_suffix(&imp.menu);

        let group = gio::SimpleActionGroup::new();
        let add = |name: &str, f: fn(&Self)| {
            let action = gio::SimpleAction::new(name, None);
            let weak = self.downgrade();
            action.connect_activate(move |_, _| {
                if let Some(r) = weak.upgrade() {
                    f(&r);
                }
            });
            group.add_action(&action);
            action
        };
        let permissions = add("permissions", |r| {
            TetherApplication::default().show_enhanced_wizard(&r.device(), WizardStart::Grants);
        });
        let _ = imp.permissions.set(permissions);
        add("setup", |r| {
            TetherApplication::default().show_enhanced_wizard(&r.device(), WizardStart::Intro);
        });
        let restart = add("restart", |r| r.call(EnhancedAction::Restart));
        let _ = imp.restart.set(restart);
        self.insert_action_group("enhanced", Some(&group));
    }

    fn activate_current(&self) {
        let app = TetherApplication::default();
        match self.imp().current.get() {
            Some(EnhancedAction::SetUp) => app.show_enhanced_setup(&self.device()),
            Some(EnhancedAction::OpenMirror) => app.open_mirror(&self.device(), None),
            Some(action @ (EnhancedAction::Rearm | EnhancedAction::Restart)) => self.call(action),
            None => {}
        }
    }

    /// `EnableWirelessDebugging()` / `RestartHelper()` with feedback.
    fn call(&self, action: EnhancedAction) {
        let imp = self.imp();
        if imp.running.replace(true) {
            return;
        }
        self.refresh();
        let app = TetherApplication::default();
        let backend = app.backend();
        let id = self.device().id();
        let row = self.clone();
        glib::spawn_future_local(async move {
            let res = match action {
                EnhancedAction::Rearm => backend.enable_wireless_debugging(&id).await,
                _ => backend.restart_helper(&id).await,
            };
            row.imp().running.set(false);
            if let Err(e) = res {
                app.toast(&match action {
                    // Translators: "Wireless debugging" is the name of an Android
                    // setting; use Android's wording in your language.
                    EnhancedAction::Rearm => gettext_f(
                        "Could not turn Wireless debugging on: {error}",
                        &[("error", &e)],
                    ),
                    _ => gettext_f(
                        "Could not restart the phone screen: {error}",
                        &[("error", &e)],
                    ),
                });
            }
            row.refresh();
        });
    }

    pub fn refresh(&self) {
        let imp = self.imp();
        let d = self.device().snapshot();
        let info = TetherApplication::default()
            .daemon_info()
            .unwrap_or_default();
        let status = enhanced_status(&d, info.adb_state, &info.adb_version);
        let state = d.enhanced_state;

        imp.icon.set_icon_name(Some(state.icon_name()));
        for c in ["success", "warning", "dim-label"] {
            imp.icon.remove_css_class(c);
        }
        imp.icon.add_css_class(state.icon_class());
        self.set_title(&status.title);
        self.set_subtitle(&glib::markup_escape_text(&status.description));

        let busy = state.is_busy() || imp.running.get();
        imp.spinner.set_visible(busy);
        imp.spinner.set_spinning(busy);

        // A ready helper that cannot mirror on this phone has nothing to open.
        let caps = EnhancedCaps::of(&d);
        let action = match status.action {
            Some(EnhancedAction::OpenMirror) if !caps.mirror => None,
            other => other,
        };
        imp.current.set(action);
        imp.action.set_visible(action.is_some() && !busy);
        if let Some(a) = action {
            imp.action.set_label(&a.label());
            imp.action.set_tooltip_text(Some(&a.tooltip()));
            if matches!(a, EnhancedAction::OpenMirror | EnhancedAction::SetUp) {
                imp.action.add_css_class("suggested-action");
            } else {
                imp.action.remove_css_class("suggested-action");
            }
            // Everything but the wizard needs the phone's Tether session.
            imp.action
                .set_sensitive(d.connected || a == EnhancedAction::SetUp);
        }
        let linked = !matches!(state, EnhancedState::Unavailable | EnhancedState::NotSetUp);
        imp.menu.set_visible(linked);
        if let Some(a) = imp.permissions.get() {
            a.set_enabled(caps.grants);
        }
        if let Some(a) = imp.restart.get() {
            a.set_enabled(d.connected && !busy);
        }
    }
}
