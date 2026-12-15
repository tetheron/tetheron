// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-app notification settings for one device → `Get/SetAppNotificationSettings`.

use std::cell::OnceCell;
use std::collections::BTreeMap;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::i18n::{gettext, gettext_f};
use crate::models::{DeviceObject, NotificationObject};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct AppSettingsDialog {
        pub device: OnceCell<DeviceObject>,
        pub group: adw::PreferencesGroup,
        pub status: adw::StatusPage,
        pub stack: gtk::Stack,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AppSettingsDialog {
        const NAME: &'static str = "TetherAppSettingsDialog";
        type Type = super::AppSettingsDialog;
        type ParentType = adw::Dialog;
    }

    impl ObjectImpl for AppSettingsDialog {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }
    }
    impl WidgetImpl for AppSettingsDialog {}
    impl AdwDialogImpl for AppSettingsDialog {}
}

glib::wrapper! {
    pub struct AppSettingsDialog(ObjectSubclass<imp::AppSettingsDialog>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl AppSettingsDialog {
    pub fn new(device: &DeviceObject) -> Self {
        let dialog: Self = glib::Object::builder()
            .property(
                "title",
                // Translators: {device} is the name of a phone; dialog title.
                gettext_f("Notifications from {device}", &[("device", &device.name())]),
            )
            .property("content-width", 480)
            .property("content-height", 560)
            .build();
        dialog
            .imp()
            .device
            .set(device.clone())
            .expect("fresh dialog");
        dialog.load();
        dialog
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let header = adw::HeaderBar::new();
        let page = adw::PreferencesPage::new();
        imp.group.set_title(&gettext("Apps"));
        imp.group.set_description(Some(&gettext(
            "Apps that are switched off are filtered on the phone and never reach this computer.",
        )));
        page.add(&imp.group);

        imp.status
            .set_icon_name(Some("preferences-system-notifications-symbolic"));
        imp.status.set_title(&gettext("No apps yet"));
        imp.status.set_description(Some(&gettext(
            "Apps appear here once the phone has sent a notification from them.",
        )));
        imp.status.add_css_class("compact");

        let spinner = gtk::Spinner::builder()
            .spinning(true)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .width_request(32)
            .height_request(32)
            .build();
        imp.stack.add_named(&spinner, Some("loading"));
        imp.stack.add_named(&page, Some("list"));
        imp.stack.add_named(&imp.status, Some("empty"));
        imp.stack.set_vexpand(true);

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&imp.stack));
        self.set_child(Some(&view));
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn load(&self) {
        let imp = self.imp();
        imp.stack.set_visible_child_name("loading");
        let app = TetherApplication::default();
        let backend = app.backend();
        let dev = self.device();
        let dialog = self.clone();
        glib::spawn_future_local(async move {
            let mut settings: BTreeMap<String, bool> =
                match backend.get_app_notification_settings(&dev.id()).await {
                    Ok(s) => s,
                    Err(e) => {
                        app.toast(&gettext_f(
                            "Could not load app settings: {error}",
                            &[("error", &e)],
                        ));
                        BTreeMap::new()
                    }
                };
            // Packages seen in the current notification list default to enabled.
            let store = dev.notifications();
            let mut names: BTreeMap<String, String> = BTreeMap::new();
            for i in 0..store.n_items() {
                if let Some(n) = store.item(i).and_downcast::<NotificationObject>() {
                    let pkg = n.package();
                    if pkg.is_empty() {
                        continue;
                    }
                    settings.entry(pkg.clone()).or_insert(true);
                    if !n.app_name().is_empty() {
                        names.insert(pkg, n.app_name());
                    }
                }
            }
            dialog.populate(settings, names);
        });
    }

    fn populate(&self, settings: BTreeMap<String, bool>, names: BTreeMap<String, String>) {
        let imp = self.imp();
        if settings.is_empty() {
            imp.stack.set_visible_child_name("empty");
            return;
        }
        // Sort by display name, case-insensitively.
        let mut entries: Vec<(String, String, bool)> = settings
            .into_iter()
            .map(|(pkg, enabled)| {
                let display = names.get(&pkg).cloned().unwrap_or_else(|| pkg.clone());
                (display, pkg, enabled)
            })
            .collect();
        entries.sort_by_key(|(display, pkg, _)| (display.to_lowercase(), pkg.clone()));

        let device_id = self.device().id();
        for (display, package, enabled) in entries {
            let row = adw::SwitchRow::builder()
                .title(&display)
                .subtitle(&package)
                .active(enabled)
                .build();
            let device_id = device_id.clone();
            let pkg = package.clone();
            row.connect_active_notify(move |row| {
                let app = TetherApplication::default();
                let backend = app.backend();
                let enabled = row.is_active();
                let device_id = device_id.clone();
                let pkg = pkg.clone();
                let row = row.clone();
                glib::spawn_future_local(async move {
                    if let Err(e) = backend
                        .set_app_notifications_enabled(&device_id, &pkg, enabled)
                        .await
                    {
                        // Translators: {app} is the package name of a phone app.
                        app.toast(&gettext_f(
                            "Could not update {app}: {error}",
                            &[("app", &pkg), ("error", &e)],
                        ));
                        // Revert without re-triggering.
                        row.set_sensitive(false);
                        row.set_active(!enabled);
                        row.set_sensitive(true);
                    }
                });
            });
            imp.group.add(&row);
        }
        imp.stack.set_visible_child_name("list");
    }
}
