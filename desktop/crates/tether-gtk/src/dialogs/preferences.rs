// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences: daemon settings (name, discoverable, desktop notifications)
//! and desktop integration (autostart, tray).

use std::cell::Cell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use tracing::warn;

use crate::application::TetherApplication;
use crate::config;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PreferencesDialog {
        pub name_row: adw::EntryRow,
        pub discoverable_row: adw::SwitchRow,
        pub desktop_notifications_row: adw::SwitchRow,
        pub autostart_row: adw::SwitchRow,
        pub tray_row: adw::SwitchRow,
        pub daemon_group: adw::PreferencesGroup,
        pub notifications_group: adw::PreferencesGroup,
        pub version_row: adw::ActionRow,
        /// Guard against feeding programmatic updates back to the daemon.
        pub updating: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PreferencesDialog {
        const NAME: &'static str = "TetherPreferencesDialog";
        type Type = super::PreferencesDialog;
        type ParentType = adw::PreferencesDialog;
    }

    impl ObjectImpl for PreferencesDialog {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }
    }
    impl WidgetImpl for PreferencesDialog {}
    impl AdwDialogImpl for PreferencesDialog {}
    impl PreferencesDialogImpl for PreferencesDialog {}
}

glib::wrapper! {
    pub struct PreferencesDialog(ObjectSubclass<imp::PreferencesDialog>)
        @extends adw::PreferencesDialog, adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl Default for PreferencesDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl PreferencesDialog {
    pub fn new() -> Self {
        let dialog: Self = glib::Object::builder()
            .property("title", "Preferences")
            .property("search-enabled", false)
            .build();
        dialog.refresh();
        dialog
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let page = adw::PreferencesPage::builder()
            .title("General")
            .icon_name("preferences-system-symbolic")
            .build();

        // --- This computer -------------------------------------------------
        imp.daemon_group.set_title("This computer");
        imp.daemon_group
            .set_description(Some("How this desktop appears to phones on the network."));
        imp.name_row.set_title("Device name");
        imp.name_row.set_show_apply_button(true);
        let dialog = self.clone();
        imp.name_row.connect_apply(move |row| {
            let name = row.text().trim().to_owned();
            if name.is_empty() {
                dialog.refresh();
                return;
            }
            dialog.call(move |b| Box::pin(async move { b.set_self_name(&name).await }));
        });
        imp.daemon_group.add(&imp.name_row);

        imp.discoverable_row.set_title("Discoverable");
        imp.discoverable_row
            .set_subtitle("Announce this computer on the local network so phones can find it");
        let dialog = self.clone();
        imp.discoverable_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let v = row.is_active();
            dialog.call(move |b| Box::pin(async move { b.set_discoverable(v).await }));
        });
        imp.daemon_group.add(&imp.discoverable_row);

        imp.version_row.set_title("Service version");
        imp.version_row.add_css_class("property");
        imp.daemon_group.add(&imp.version_row);
        page.add(&imp.daemon_group);

        // --- Notifications -------------------------------------------------
        imp.notifications_group.set_title("Notifications");
        imp.desktop_notifications_row
            .set_title("Show phone notifications on this desktop");
        imp.desktop_notifications_row.set_subtitle(
            "Mirror them as regular desktop notifications with reply and dismiss actions",
        );
        let dialog = self.clone();
        imp.desktop_notifications_row
            .connect_active_notify(move |row| {
                if dialog.imp().updating.get() {
                    return;
                }
                let v = row.is_active();
                dialog.call(move |b| {
                    Box::pin(async move { b.set_show_desktop_notifications(v).await })
                });
            });
        imp.notifications_group.add(&imp.desktop_notifications_row);
        page.add(&imp.notifications_group);

        // --- Desktop integration -------------------------------------------
        let desktop_group = adw::PreferencesGroup::builder()
            .title("Desktop integration")
            .build();
        imp.autostart_row
            .set_title("Start Tether in background at login");
        imp.autostart_row
            .set_subtitle("Adds an autostart entry that launches `tether --background`");
        let dialog = self.clone();
        imp.autostart_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            if let Err(e) = config::set_autostart(row.is_active()) {
                warn!("autostart: {e}");
                TetherApplication::default()
                    .toast(&format!("Could not update autostart entry: {e}"));
                dialog.refresh();
            }
        });
        desktop_group.add(&imp.autostart_row);

        imp.tray_row.set_title("Show tray icon");
        imp.tray_row.set_subtitle(
            "Status icon with battery and quick actions; keeps Tether running when the window is closed",
        );
        #[cfg(not(feature = "tray"))]
        {
            imp.tray_row.set_sensitive(false);
            imp.tray_row.set_subtitle("Not available in this build");
        }
        let dialog = self.clone();
        imp.tray_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            TetherApplication::default().set_tray_enabled(row.is_active());
        });
        desktop_group.add(&imp.tray_row);
        page.add(&desktop_group);

        self.add(&page);
    }

    /// Pull current values from the app (daemon info + gtk.toml).
    pub fn refresh(&self) {
        let imp = self.imp();
        let app = TetherApplication::default();
        imp.updating.set(true);
        let info = app.daemon_info();
        let available = info.is_some();
        imp.daemon_group.set_sensitive(available);
        imp.notifications_group.set_sensitive(available);
        match info {
            Some(info) => {
                if !imp.name_row.has_focus() {
                    imp.name_row.set_text(&info.self_name);
                }
                imp.discoverable_row.set_active(info.discoverable);
                imp.desktop_notifications_row
                    .set_active(info.show_desktop_notifications);
                imp.version_row.set_subtitle(&if info.version.is_empty() {
                    "unknown".to_owned()
                } else {
                    info.version.clone()
                });
                imp.daemon_group
                    .set_description(Some("How this desktop appears to phones on the network."));
            }
            None => {
                imp.version_row
                    .set_subtitle("Tether service is not running");
                imp.daemon_group
                    .set_description(Some("Start the Tether service to change these settings."));
            }
        }
        imp.autostart_row.set_active(config::autostart_enabled());
        imp.tray_row.set_active(app.config().show_tray);
        imp.updating.set(false);
    }

    fn call<F>(&self, f: F)
    where
        F: FnOnce(
                std::sync::Arc<dyn crate::backend::Backend>,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = crate::backend::Result<()>>>,
            > + 'static,
    {
        let app = TetherApplication::default();
        let backend = app.backend();
        let dialog = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = f(backend).await {
                app.toast(&format!("Could not save setting: {e}"));
                dialog.refresh();
            }
        });
    }
}
