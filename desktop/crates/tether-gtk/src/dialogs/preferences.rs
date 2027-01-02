// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences: daemon settings (name, discoverable, desktop notifications,
//! message notifications, do not disturb sync, download folder, auto-accept,
//! clipboard sync, calls, update check) and desktop integration (autostart,
//! tray).

use std::cell::Cell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};
use tracing::warn;

use crate::application::TetherApplication;
use crate::backend::ClipboardSyncMode;
use crate::clipboard::ClipboardSync;
use crate::config;
use crate::i18n::{gettext, gettext_f};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PreferencesDialog {
        pub name_row: adw::EntryRow,
        pub discoverable_row: adw::SwitchRow,
        pub desktop_notifications_row: adw::SwitchRow,
        pub message_notifications_row: adw::SwitchRow,
        pub group_notifications_row: adw::SwitchRow,
        pub dnd_sync_row: adw::SwitchRow,
        pub file_manager_row: adw::SwitchRow,
        pub download_dir_row: adw::ActionRow,
        pub download_dir_button: gtk::Button,
        pub auto_accept_row: adw::SwitchRow,
        pub clipboard_row: adw::ComboRow,
        pub autostart_row: adw::SwitchRow,
        pub tray_row: adw::SwitchRow,
        pub daemon_group: adw::PreferencesGroup,
        pub notifications_group: adw::PreferencesGroup,
        pub files_group: adw::PreferencesGroup,
        pub clipboard_group: adw::PreferencesGroup,
        pub calls_group: adw::PreferencesGroup,
        pub call_audio_row: adw::SwitchRow,
        pub ringtone_row: adw::SwitchRow,
        pub pause_media_row: adw::SwitchRow,
        pub version_row: adw::ActionRow,
        pub update_check_row: adw::SwitchRow,
        pub check_now_row: adw::ActionRow,
        pub check_now_button: gtk::Button,
        pub screen_off_row: adw::SwitchRow,
        pub software_decoding_row: adw::SwitchRow,
        pub adb_row: adw::ActionRow,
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
            .property("title", gettext("Preferences"))
            .property("search-enabled", false)
            .build();
        dialog.refresh();
        dialog
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let page = adw::PreferencesPage::builder()
            .title(gettext("General"))
            .icon_name("preferences-system-symbolic")
            .build();

        // --- This computer -------------------------------------------------
        imp.daemon_group.set_title(&gettext("This computer"));
        imp.daemon_group.set_description(Some(&gettext(
            "How this desktop appears to phones on the network.",
        )));
        imp.name_row.set_title(&gettext("Device name"));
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

        imp.discoverable_row.set_title(&gettext("Discoverable"));
        imp.discoverable_row.set_subtitle(&gettext(
            "Announce this computer on the local network so phones can find it",
        ));
        let dialog = self.clone();
        imp.discoverable_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let v = row.is_active();
            dialog.call(move |b| Box::pin(async move { b.set_discoverable(v).await }));
        });
        imp.daemon_group.add(&imp.discoverable_row);

        imp.version_row.set_title(&gettext("Service version"));
        imp.version_row.add_css_class("property");
        imp.daemon_group.add(&imp.version_row);

        imp.update_check_row
            .set_title(&gettext("Check for updates"));
        imp.update_check_row.set_subtitle(&gettext(
            "Once a day, ask GitHub whether a newer Tetheron exists",
        ));
        let dialog = self.clone();
        imp.update_check_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let v = row.is_active();
            dialog.call(move |b| Box::pin(async move { b.set_update_check(v).await }));
        });
        imp.daemon_group.add(&imp.update_check_row);

        // The subtitle shows the outcome of the last "Check now".
        imp.check_now_row.set_title(&gettext("Check now"));
        imp.check_now_row.set_subtitle_lines(0);
        imp.check_now_button.set_icon_name("view-refresh-symbolic");
        imp.check_now_button.add_css_class("flat");
        imp.check_now_button.set_valign(gtk::Align::Center);
        imp.check_now_button
            .set_tooltip_text(Some(&gettext("Check now")));
        let dialog = self.clone();
        imp.check_now_button
            .connect_clicked(move |_| dialog.check_for_updates());
        imp.check_now_row.add_suffix(&imp.check_now_button);
        imp.check_now_row
            .set_activatable_widget(Some(&imp.check_now_button));
        imp.daemon_group.add(&imp.check_now_row);
        page.add(&imp.daemon_group);

        // --- Notifications -------------------------------------------------
        imp.notifications_group.set_title(&gettext("Notifications"));
        imp.desktop_notifications_row
            .set_title(&gettext("Show phone notifications on this desktop"));
        imp.desktop_notifications_row.set_subtitle(&gettext(
            "Mirror them as regular desktop notifications with reply and dismiss actions",
        ));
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

        imp.message_notifications_row
            .set_title(&gettext("Notify about new messages"));
        imp.message_notifications_row.set_subtitle(&gettext(
            "Desktop notification with a Reply action for incoming SMS/MMS (not while the thread is open)",
        ));
        let dialog = self.clone();
        imp.message_notifications_row
            .connect_active_notify(move |row| {
                if dialog.imp().updating.get() {
                    return;
                }
                let v = row.is_active();
                dialog.call(move |b| Box::pin(async move { b.set_message_notifications(v).await }));
            });
        imp.notifications_group.add(&imp.message_notifications_row);

        imp.group_notifications_row
            .set_title(&gettext("Group pop-ups by app"));
        imp.group_notifications_row.set_subtitle(&gettext(
            "One pop-up for each phone app. Dismissing it dismisses all of that app's notifications on the phone.",
        ));
        let dialog = self.clone();
        imp.group_notifications_row
            .connect_active_notify(move |row| {
                if dialog.imp().updating.get() {
                    return;
                }
                let v = row.is_active();
                dialog.call(move |b| {
                    Box::pin(async move { b.set_group_notifications_by_app(v).await })
                });
            });
        imp.notifications_group.add(&imp.group_notifications_row);

        // The subtitle is set in `refresh`: it depends on the desktop.
        imp.dnd_sync_row.set_title(&gettext("Sync do not disturb"));
        let dialog = self.clone();
        imp.dnd_sync_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let v = row.is_active();
            dialog.call(move |b| Box::pin(async move { b.set_dnd_sync(v).await }));
        });
        imp.notifications_group.add(&imp.dnd_sync_row);
        page.add(&imp.notifications_group);

        // --- Calls -------------------------------------------------------------
        imp.calls_group.set_title(&gettext("Calls"));
        imp.call_audio_row
            .set_title(&gettext("Answer calls on this PC"));
        imp.call_audio_row.set_subtitle(&gettext(
            "Route call audio to the PC's speakers and microphone when you answer (needs Bluetooth call audio)",
        ));
        let dialog = self.clone();
        imp.call_audio_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let v = row.is_active();
            dialog.call(move |b| Box::pin(async move { b.set_call_audio_on_pc(v).await }));
        });
        imp.calls_group.add(&imp.call_audio_row);

        imp.ringtone_row.set_title(&gettext("Ring on this PC"));
        imp.ringtone_row.set_subtitle(&gettext(
            "Play a ringtone here for incoming calls (not while the phone is silenced or Do not disturb is on)",
        ));
        let dialog = self.clone();
        imp.ringtone_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let v = row.is_active();
            dialog.call(move |b| Box::pin(async move { b.set_call_ringtone(v).await }));
        });
        imp.calls_group.add(&imp.ringtone_row);

        imp.pause_media_row
            .set_title(&gettext("Pause media during calls"));
        imp.pause_media_row.set_subtitle(&gettext(
            "Pause music and videos playing on this desktop while a call rings or is active, and resume afterwards",
        ));
        let dialog = self.clone();
        imp.pause_media_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let v = row.is_active();
            dialog.call(move |b| Box::pin(async move { b.set_pause_media_on_call(v).await }));
        });
        imp.calls_group.add(&imp.pause_media_row);
        page.add(&imp.calls_group);

        // --- Files -----------------------------------------------------------
        imp.files_group.set_title(&gettext("Files"));
        imp.download_dir_row.set_title(&gettext("Download folder"));
        imp.download_dir_row
            .set_subtitle(&gettext("Files sent from the phone are saved here"));
        imp.download_dir_row.add_css_class("property");
        imp.download_dir_button
            .set_icon_name("folder-open-symbolic");
        imp.download_dir_button.add_css_class("flat");
        imp.download_dir_button.set_valign(gtk::Align::Center);
        imp.download_dir_button
            .set_tooltip_text(Some(&gettext("Choose a folder")));
        let dialog = self.clone();
        imp.download_dir_button
            .connect_clicked(move |_| dialog.pick_download_dir());
        imp.download_dir_row.add_suffix(&imp.download_dir_button);
        imp.download_dir_row
            .set_activatable_widget(Some(&imp.download_dir_button));
        imp.files_group.add(&imp.download_dir_row);

        imp.auto_accept_row
            .set_title(&gettext("Accept files from paired phones automatically"));
        imp.auto_accept_row.set_subtitle(&gettext(
            "When off, Tetheron asks before each incoming transfer",
        ));
        let dialog = self.clone();
        imp.auto_accept_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let v = row.is_active();
            dialog.call(move |b| Box::pin(async move { b.set_auto_accept_files(v).await }));
        });
        imp.files_group.add(&imp.auto_accept_row);

        imp.file_manager_row
            .set_title(&gettext("Send to phone from the file manager"));
        imp.file_manager_row.set_subtitle(&gettext(
            "Adds an entry for each paired phone to the right-click menu of files. Switching this off removes the entries.",
        ));
        let dialog = self.clone();
        imp.file_manager_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let v = row.is_active();
            dialog.call(move |b| Box::pin(async move { b.set_file_manager_entries(v).await }));
        });
        imp.files_group.add(&imp.file_manager_row);
        page.add(&imp.files_group);

        // --- Clipboard ---------------------------------------------------------
        imp.clipboard_group.set_title(&gettext("Clipboard"));
        imp.clipboard_group.set_description(Some(&if ClipboardSync::is_wayland() {
            gettext("On Wayland, text copied on this desktop is sent to the phone only while the Tetheron window is focused.")
        } else {
            gettext("Text copied on this desktop is pushed to the phone; text the phone shares via the Tetheron tile lands on this clipboard.")
        }));
        imp.clipboard_row.set_title(&gettext("Sync clipboard"));
        let labels: Vec<String> = ClipboardSyncMode::ALL.iter().map(|m| m.label()).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        imp.clipboard_row
            .set_model(Some(&gtk::StringList::new(&labels)));
        let dialog = self.clone();
        imp.clipboard_row.connect_selected_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let mode = ClipboardSyncMode::ALL
                .get(row.selected() as usize)
                .copied()
                .unwrap_or_default();
            dialog.call(move |b| Box::pin(async move { b.set_clipboard_sync(mode).await }));
        });
        imp.clipboard_group.add(&imp.clipboard_row);
        page.add(&imp.clipboard_group);

        // --- Phone screen ----------------------------------------------------
        let screen_group = adw::PreferencesGroup::builder()
            .title(gettext("Phone screen"))
            .build();
        imp.screen_off_row.set_title(&gettext(
            "Turn the phone's screen off while it is shown here",
        ));
        imp.screen_off_row
            .set_subtitle(&gettext("Applies when a phone-screen window opens; the button in that window switches it at any time"));
        let dialog = self.clone();
        imp.screen_off_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let on = row.is_active();
            TetherApplication::default().update_config(|c| c.mirror_screen_off = on);
        });
        screen_group.add(&imp.screen_off_row);
        imp.software_decoding_row
            .set_title(&gettext("Decode video without the graphics card"));
        imp.software_decoding_row.set_subtitle(&gettext(
            "Slower, but helps when the picture is garbled or missing. Takes effect the next time a phone-screen window opens",
        ));
        #[cfg(not(feature = "mirror"))]
        {
            imp.software_decoding_row.set_sensitive(false);
            imp.software_decoding_row
                .set_subtitle(&gettext("This build of Tetheron cannot show video"));
        }
        let dialog = self.clone();
        imp.software_decoding_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            let on = row.is_active();
            TetherApplication::default().update_config(|c| c.mirror_software_decoding = on);
        });
        screen_group.add(&imp.software_decoding_row);
        imp.adb_row
            .set_title(&gettext("Developer connection tool (adb)"));
        imp.adb_row.set_subtitle_lines(0);
        imp.adb_row.add_css_class("property");
        screen_group.add(&imp.adb_row);
        page.add(&screen_group);

        // --- Desktop integration -------------------------------------------
        let desktop_group = adw::PreferencesGroup::builder()
            .title(gettext("Desktop integration"))
            .build();
        imp.autostart_row
            .set_title(&gettext("Start Tetheron in background at login"));
        imp.autostart_row.set_subtitle(&gettext(
            "Adds an autostart entry that launches `tether --background`",
        ));
        let dialog = self.clone();
        imp.autostart_row.connect_active_notify(move |row| {
            if dialog.imp().updating.get() {
                return;
            }
            if let Err(e) = config::set_autostart(row.is_active()) {
                warn!("autostart: {e}");
                TetherApplication::default().toast(&gettext_f(
                    "Could not update autostart entry: {error}",
                    &[("error", &e)],
                ));
                dialog.refresh();
            }
        });
        desktop_group.add(&imp.autostart_row);

        imp.tray_row.set_title(&gettext("Show tray icon"));
        imp.tray_row.set_subtitle(&gettext(
            "Status icon with battery and quick actions; keeps Tetheron running when the window is closed",
        ));
        #[cfg(not(feature = "tray"))]
        {
            imp.tray_row.set_sensitive(false);
            imp.tray_row
                .set_subtitle(&gettext("Not available in this build"));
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

    fn pick_download_dir(&self) {
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Download folder"))
            .modal(true)
            .build();
        if let Some(cur) = TetherApplication::default()
            .daemon_info()
            .map(|i| i.download_dir)
            .filter(|d| !d.is_empty())
        {
            dialog.set_initial_folder(Some(&gio::File::for_path(cur)));
        }
        let root = self.root().and_downcast::<gtk::Window>();
        let prefs = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(folder) = dialog.select_folder_future(root.as_ref()).await {
                if let Some(path) = folder.path() {
                    let p = path.to_string_lossy().into_owned();
                    prefs.call(move |b| Box::pin(async move { b.set_download_dir(&p).await }));
                }
            }
        });
    }

    /// "Check now": ask the daemon to look for a newer Tetheron and show the
    /// outcome in the row. A newer version also reaches the window's banner
    /// through the daemon's properties.
    fn check_for_updates(&self) {
        let imp = self.imp();
        imp.check_now_button.set_sensitive(false);
        let backend = TetherApplication::default().backend();
        let dialog = self.clone();
        glib::spawn_future_local(async move {
            let outcome = match backend.check_for_updates().await {
                Ok(version) if version.is_empty() => gettext("Tetheron is up to date"),
                // Translators: {version} is a version number such as 0.7.0.
                Ok(version) => {
                    gettext_f("Tetheron {version} is available", &[("version", &version)])
                }
                Err(e) => {
                    warn!("update check: {e}");
                    e.to_string()
                }
            };
            let imp = dialog.imp();
            imp.check_now_row
                .set_subtitle(&glib::markup_escape_text(&outcome));
            imp.check_now_button.set_sensitive(true);
        });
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
        imp.files_group.set_sensitive(available);
        imp.clipboard_group.set_sensitive(available);
        imp.calls_group.set_sensitive(available);
        match info {
            Some(info) => {
                if !imp.name_row.has_focus() {
                    imp.name_row.set_text(&info.self_name);
                }
                imp.discoverable_row.set_active(info.discoverable);
                imp.desktop_notifications_row
                    .set_active(info.show_desktop_notifications);
                imp.message_notifications_row
                    .set_active(info.message_notifications);
                imp.group_notifications_row
                    .set_active(info.group_notifications_by_app);
                imp.dnd_sync_row.set_active(info.dnd_sync);
                // Without a switch on this desktop there is nothing to sync.
                let has_dnd_switch = !info.dnd_sync_desktop.is_empty();
                imp.dnd_sync_row.set_sensitive(has_dnd_switch);
                imp.dnd_sync_row.set_subtitle(&if has_dnd_switch {
                    gettext("A change on this computer or on the phone is copied to the other")
                } else {
                    gettext("This desktop has no do-not-disturb switch that Tetheron knows")
                });
                imp.update_check_row.set_active(info.update_check);
                imp.check_now_row.set_sensitive(info.update_check);
                imp.file_manager_row.set_active(info.file_manager_entries);
                imp.download_dir_row
                    .set_subtitle(&if info.download_dir.is_empty() {
                        "~/Downloads/Tether".to_owned()
                    } else {
                        info.download_dir.clone()
                    });
                imp.auto_accept_row.set_active(info.auto_accept_files);
                imp.call_audio_row.set_active(info.call_audio_on_pc);
                imp.ringtone_row.set_active(info.call_ringtone);
                imp.pause_media_row.set_active(info.pause_media_on_call);
                let idx = ClipboardSyncMode::ALL
                    .iter()
                    .position(|m| *m == info.clipboard_sync)
                    .unwrap_or(3);
                imp.clipboard_row.set_selected(idx as u32);
                imp.version_row.set_subtitle(&if info.version.is_empty() {
                    // Translators: shown in place of a version number.
                    gettext("unknown")
                } else {
                    info.version.clone()
                });
                imp.daemon_group.set_description(Some(&gettext(
                    "How this desktop appears to phones on the network.",
                )));
            }
            None => {
                imp.version_row
                    .set_subtitle(&gettext("Tetheron service is not running"));
                imp.daemon_group.set_description(Some(&gettext(
                    "Start the Tetheron service to change these settings.",
                )));
            }
        }
        let cfg = app.config();
        imp.screen_off_row.set_active(cfg.mirror_screen_off);
        imp.software_decoding_row
            .set_active(cfg.mirror_software_decoding);
        let adb = app.daemon_info().unwrap_or_default();
        imp.adb_row.set_subtitle(&gtk::glib::markup_escape_text(
            &adb.adb_state.summary(&adb.adb_version),
        ));
        imp.autostart_row.set_active(config::autostart_enabled());
        imp.tray_row.set_active(cfg.show_tray);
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
                app.toast(&gettext_f(
                    "Could not save setting: {error}",
                    &[("error", &e)],
                ));
                dialog.refresh();
            }
        });
    }
}
