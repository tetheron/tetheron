// SPDX-License-Identifier: GPL-3.0-or-later
//! `TetherApplication`: owns the backend, the device model, the window, the
//! tray, the clipboard sync, the call windows and the background-event loop
//! that keeps them in sync.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib::WeakRef;
use gtk::{gio, glib};
use tracing::{info, warn};

use crate::apps::{pin, AppLaunch};
use crate::backend::apps::{app_window_block, push_recent, AppWindowBlock};
use crate::backend::calls::{
    dial_sim_error, sim_choice_label, usable_sub_id, DialSimError, DEFAULT_SIM,
};
use crate::backend::pairing::{pairing_failure, pairing_success};
use crate::backend::AppInfo;
use crate::backend::{
    AudioTarget, Backend, BackendEvent, BtState, DaemonInfo, DeviceSnapshot, OfferedFile,
};
use crate::calls::CallUi;
use crate::clipboard::ClipboardSync;
use crate::config::{GtkConfig, APP_ID};
use crate::dialogs::{
    image_viewer, AddAddressDialog, AppSettingsDialog, FileOfferDialog, PreferencesDialog,
    QrDialog, WebcamSetupDialog,
};
use crate::enhance::{EnhanceUi, WizardStart};
use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::mirror::{MirrorTarget, MirrorUi};
use crate::models::DeviceObject;
#[cfg(feature = "tray")]
use crate::tray::{self, TrayCommand, TrayDevice};
use crate::util;
use crate::window::TetherWindow;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TetherApplication {
        pub backend: OnceCell<Arc<dyn Backend>>,
        pub events: RefCell<Option<crate::backend::EventReceiver>>,
        pub mock: Cell<bool>,
        pub background: Cell<bool>,
        pub devices: OnceCell<gio::ListStore>,
        pub daemon_info: RefCell<Option<DaemonInfo>>,
        pub daemon_available: Cell<bool>,
        pub config: RefCell<GtkConfig>,
        pub window: RefCell<Option<TetherWindow>>,
        pub qr_dialog: RefCell<Option<WeakRef<QrDialog>>>,
        /// The "Virtual camera" set-up dialog (one for the machine).
        pub webcam_dialog: RefCell<Option<WeakRef<WebcamSetupDialog>>>,
        pub preferences: RefCell<Option<WeakRef<PreferencesDialog>>>,
        pub hold_guard: RefCell<Option<gio::ApplicationHoldGuard>>,
        pub clipboard: ClipboardSync,
        /// Devices with a pending (debounced) conversations re-fetch.
        pub conv_refresh_pending: RefCell<HashSet<String>>,
        /// Incoming-call banners, in-call windows, Bluetooth pairing dialogs.
        pub calls: CallUi,
        /// Phone-screen windows.
        pub mirrors: MirrorUi,
        /// Phone-screen set-up wizards.
        pub enhance: EnhanceUi,
        /// `--mirror <id>` given at launch: `(device id, screen off)`, opened
        /// once the device is known.
        pub pending_mirror: RefCell<Option<(String, bool)>>,
        /// `--pairing-qr` given at launch, or "Show pairing QR" asked for
        /// before the daemon answered: the dialog opens once it can.
        pub pending_qr: Cell<bool>,
        /// `--app <device> <package>` given at launch, likewise.
        pub pending_app: RefCell<Option<AppLaunch>>,
        /// Keeps the process alive between a `--mirror` launch and its window.
        pub mirror_hold: RefCell<Option<gio::ApplicationHoldGuard>>,
        #[cfg(feature = "tray")]
        pub tray: RefCell<Option<tray::TrayHandle>>,
        #[cfg(feature = "tray")]
        pub tray_cmd_tx: RefCell<Option<async_channel::Sender<TrayCommand>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TetherApplication {
        const NAME: &'static str = "TetherApplication";
        type Type = super::TetherApplication;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for TetherApplication {}

    impl ApplicationImpl for TetherApplication {
        fn startup(&self) {
            self.parent_startup();
            let app = self.obj();
            app.setup_resources();
            app.setup_actions();
            app.setup_backend();
            app.imp().clipboard.start(&app);
            #[cfg(feature = "tray")]
            if app.config().show_tray {
                app.start_tray();
            }
            if app.imp().background.get() {
                info!("starting in background");
                app.ensure_hold();
            }
        }

        fn activate(&self) {
            self.parent_activate();
            let app = self.obj();
            if app.imp().background.replace(false) {
                // First activation in background mode: stay hidden.
                return;
            }
            app.present_window();
        }
    }

    impl GtkApplicationImpl for TetherApplication {}
    impl AdwApplicationImpl for TetherApplication {}
}

glib::wrapper! {
    pub struct TetherApplication(ObjectSubclass<imp::TetherApplication>)
        @extends adw::Application, gtk::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl TetherApplication {
    pub fn new(mock: bool, launch: Option<AppLaunch>) -> Self {
        let app: Self = glib::Object::builder()
            .property(
                "application-id",
                if mock {
                    crate::config::APP_ID_MOCK
                } else {
                    APP_ID
                },
            )
            .property("flags", gio::ApplicationFlags::empty())
            .property("resource-base-path", "/org/tether/Tether")
            .build();
        app.imp().mock.set(mock);
        *app.imp().pending_app.borrow_mut() = launch;
        *app.imp().config.borrow_mut() = GtkConfig::load();

        app.add_main_option(
            "background",
            glib::Char::from(b'b'),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            &gettext("Start without showing the window (tray only)"),
            None,
        );
        app.add_main_option(
            "mock",
            glib::Char::from(0u8),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            &gettext("Run against an in-process fake daemon (needs the `mock` feature)"),
            None,
        );
        app.add_main_option(
            "mirror",
            glib::Char::from(0u8),
            glib::OptionFlags::NONE,
            glib::OptionArg::String,
            &gettext("Open the phone-screen window of a device"),
            // Translators: in the output of "tether --help": stands for the
            // value of the option --mirror, the id of a device.
            Some(&gettext("DEVICE-ID")),
        );
        app.add_main_option(
            "screen-off",
            glib::Char::from(0u8),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            &gettext("With --mirror: turn the phone's own screen off while it is shown"),
            None,
        );
        app.add_main_option(
            "pairing-qr",
            glib::Char::from(0u8),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            &gettext("Open the window with the pairing QR code"),
            None,
        );
        app.connect_handle_local_options(|app, opts| {
            if opts.contains("background") {
                app.imp().background.set(true);
            }
            if opts.contains("pairing-qr") {
                // A running instance shows the dialog; this process is done.
                if app.register(gio::Cancellable::NONE).is_ok() && app.is_remote() {
                    app.activate_action("pairing-qr", None);
                    return 0;
                }
                // First instance: the window opens as usual, and the dialog
                // follows as soon as the daemon has answered.
                app.imp().pending_qr.set(true);
                app.imp().background.set(false);
            }
            if let Ok(Some(id)) = opts.lookup::<String>("mirror") {
                let screen_off = opts.contains("screen-off");
                // A running instance opens the window; this process is done.
                if app.register(gio::Cancellable::NONE).is_ok() && app.is_remote() {
                    app.activate_action("mirror", Some(&(id, screen_off).to_variant()));
                    return 0;
                }
                // First instance: only the mirror window, not the main one.
                *app.imp().pending_mirror.borrow_mut() = Some((id, screen_off));
                app.imp().background.set(true);
                *app.imp().mirror_hold.borrow_mut() = Some(app.hold());
            }
            let launch = app.imp().pending_app.borrow().clone();
            if let Some(launch) = launch {
                if app.register(gio::Cancellable::NONE).is_ok() && app.is_remote() {
                    app.activate_action(
                        "open-app",
                        Some(&(launch.device, launch.package).to_variant()),
                    );
                    return 0;
                }
                // First instance: only the app's window.
                app.imp().background.set(true);
                *app.imp().mirror_hold.borrow_mut() = Some(app.hold());
            }
            -1
        });
        app
    }

    /// The running application instance.
    pub fn default() -> Self {
        gio::Application::default()
            .and_downcast::<Self>()
            .expect("TetherApplication is the default application")
    }

    pub fn backend(&self) -> Arc<dyn Backend> {
        self.imp()
            .backend
            .get()
            .expect("backend initialised in startup")
            .clone()
    }

    pub fn devices(&self) -> &gio::ListStore {
        self.imp()
            .devices
            .get_or_init(gio::ListStore::new::<DeviceObject>)
    }

    pub fn device_by_id(&self, id: &str) -> Option<DeviceObject> {
        let store = self.devices();
        (0..store.n_items())
            .filter_map(|i| store.item(i).and_downcast::<DeviceObject>())
            .find(|d| d.id() == id)
    }

    /// All devices with an authenticated session.
    pub fn connected_devices(&self) -> Vec<DeviceObject> {
        let store = self.devices();
        (0..store.n_items())
            .filter_map(|i| store.item(i).and_downcast::<DeviceObject>())
            .filter(|d| d.connected())
            .collect()
    }

    pub fn daemon_info(&self) -> Option<DaemonInfo> {
        self.imp().daemon_info.borrow().clone()
    }

    pub fn daemon_available(&self) -> bool {
        self.imp().daemon_available.get()
    }

    pub fn is_mock(&self) -> bool {
        self.imp().mock.get()
    }

    pub fn config(&self) -> GtkConfig {
        self.imp().config.borrow().clone()
    }

    pub fn update_config(&self, f: impl FnOnce(&mut GtkConfig)) {
        let mut cfg = self.imp().config.borrow_mut();
        f(&mut cfg);
        cfg.save();
    }

    /// The clipboard sync manager.
    pub fn clipboard(&self) -> &ClipboardSync {
        &self.imp().clipboard
    }

    /// Call windows manager.
    pub fn call_ui(&self) -> &CallUi {
        &self.imp().calls
    }

    /// Phone-screen windows manager.
    pub fn mirror_ui(&self) -> &MirrorUi {
        &self.imp().mirrors
    }

    /// Phone-screen set-up wizards manager.
    pub fn enhance_ui(&self) -> &EnhanceUi {
        &self.imp().enhance
    }

    /// Replace the cached daemon properties (after an explicit re-read).
    pub fn set_daemon_info(&self, info: DaemonInfo) {
        *self.imp().daemon_info.borrow_mut() = Some(info);
        self.daemon_info_changed();
    }

    /// The main window, if it has been created.
    pub fn window(&self) -> Option<TetherWindow> {
        self.imp().window.borrow().clone()
    }

    /// True when closing the window should hide it instead of quitting.
    pub fn runs_in_background(&self) -> bool {
        #[cfg(feature = "tray")]
        {
            self.imp().tray.borrow().is_some() || self.imp().hold_guard.borrow().is_some()
        }
        #[cfg(not(feature = "tray"))]
        {
            self.imp().hold_guard.borrow().is_some()
        }
    }

    fn ensure_hold(&self) {
        let mut guard = self.imp().hold_guard.borrow_mut();
        if guard.is_none() {
            *guard = Some(self.hold());
        }
    }

    fn release_hold(&self) {
        self.imp().hold_guard.borrow_mut().take();
    }

    // ---------------------------------------------------------------------
    // Setup
    // ---------------------------------------------------------------------

    fn setup_resources(&self) {
        if let Some(display) = gtk::gdk::Display::default() {
            let theme = gtk::IconTheme::for_display(&display);
            theme.add_resource_path("/org/tether/Tether/icons");
            let css = gtk::CssProvider::new();
            css.load_from_resource("/org/tether/Tether/style.css");
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        gtk::Window::set_default_icon_name(APP_ID);
    }

    fn setup_actions(&self) {
        let quit = gio::ActionEntry::builder("quit")
            .activate(|app: &Self, _, _| app.quit_app())
            .build();
        let show = gio::ActionEntry::builder("show-window")
            .activate(|app: &Self, _, _| {
                app.present_window();
            })
            .build();
        let qr = gio::ActionEntry::builder("pairing-qr")
            .activate(|app: &Self, _, _| app.show_pairing_qr())
            .build();
        let add = gio::ActionEntry::builder("add-address")
            .activate(|app: &Self, _, _| app.show_add_address())
            .build();
        let prefs = gio::ActionEntry::builder("preferences")
            .activate(|app: &Self, _, _| app.show_preferences())
            .build();
        let about = gio::ActionEntry::builder("about")
            .activate(|app: &Self, _, _| app.show_about())
            .build();
        let retry = gio::ActionEntry::builder("retry-service")
            .activate(|app: &Self, _, _| app.retry_service())
            .build();
        let select = gio::ActionEntry::builder("select-device")
            .parameter_type(Some(&String::static_variant_type()))
            .activate(|app: &Self, _, param| {
                if let Some(id) = param.and_then(|p| p.get::<String>()) {
                    let win = app.present_window();
                    if let Some(dev) = app.device_by_id(&id) {
                        win.select_device(&dev);
                    }
                }
            })
            .build();
        let app_settings = gio::ActionEntry::builder("app-notification-settings")
            .parameter_type(Some(&String::static_variant_type()))
            .activate(|app: &Self, _, param| {
                if let Some(id) = param.and_then(|p| p.get::<String>()) {
                    if let Some(dev) = app.device_by_id(&id) {
                        let win = app.present_window();
                        AppSettingsDialog::new(&dev).present(Some(&win));
                    }
                }
            })
            .build();
        let send_files = gio::ActionEntry::builder("send-files")
            .parameter_type(Some(&String::static_variant_type()))
            .activate(|app: &Self, _, param| {
                if let Some(id) = param.and_then(|p| p.get::<String>()) {
                    if let Some(dev) = app.device_by_id(&id) {
                        app.pick_and_send_files(&dev);
                    }
                }
            })
            .build();
        let send_clipboard = gio::ActionEntry::builder("send-clipboard")
            .parameter_type(Some(&String::static_variant_type()))
            .activate(|app: &Self, _, param| {
                if let Some(id) = param.and_then(|p| p.get::<String>()) {
                    if let Some(dev) = app.device_by_id(&id) {
                        app.clipboard().send_now(app, &dev);
                    }
                }
            })
            .build();
        let copy_phone_clipboard = gio::ActionEntry::builder("copy-phone-clipboard")
            .parameter_type(Some(&String::static_variant_type()))
            .activate(|app: &Self, _, param| {
                if let Some(id) = param.and_then(|p| p.get::<String>()) {
                    if let Some(dev) = app.device_by_id(&id) {
                        // Presenting first gives us a Wayland input serial on
                        // most compositors.
                        app.present_window();
                        app.clipboard().copy_last(app, &dev);
                    }
                }
            })
            .build();
        let open_folder = gio::ActionEntry::builder("open-folder")
            .parameter_type(Some(&String::static_variant_type()))
            .activate(|_: &Self, _, param| {
                if let Some(path) = param.and_then(|p| p.get::<String>()) {
                    image_viewer::open_containing_folder(&path);
                }
            })
            .build();
        let open_file = gio::ActionEntry::builder("open-file")
            .parameter_type(Some(&String::static_variant_type()))
            .activate(|_: &Self, _, param| {
                if let Some(path) = param.and_then(|p| p.get::<String>()) {
                    image_viewer::open_with_default_app(&path);
                }
            })
            .build();
        let open_call = gio::ActionEntry::builder("open-call")
            .parameter_type(Some(&String::static_variant_type()))
            .activate(|app: &Self, _, param| {
                if let Some(id) = param.and_then(|p| p.get::<String>()) {
                    if let Some(dev) = app.device_by_id(&id) {
                        app.open_in_call(&dev);
                    }
                }
            })
            .build();
        let show_calls = gio::ActionEntry::builder("show-calls")
            .parameter_type(Some(&String::static_variant_type()))
            .activate(|app: &Self, _, param| {
                if let Some(id) = param.and_then(|p| p.get::<String>()) {
                    if let Some(dev) = app.device_by_id(&id) {
                        app.show_calls_tab(&dev, None);
                    }
                }
            })
            .build();
        let mirror = gio::ActionEntry::builder("mirror")
            .parameter_type(Some(&<(String, bool)>::static_variant_type()))
            .activate(|app: &Self, _, param| {
                if let Some((id, screen_off)) = param.and_then(|p| p.get::<(String, bool)>()) {
                    app.open_mirror_by_id(&id, screen_off);
                }
            })
            .build();
        let open_app = gio::ActionEntry::builder("open-app")
            .parameter_type(Some(&<(String, String)>::static_variant_type()))
            .activate(|app: &Self, _, param| {
                if let Some((device, package)) = param.and_then(|p| p.get::<(String, String)>()) {
                    app.open_app_by_id(&device, &package);
                }
            })
            .build();
        self.add_action_entries([
            open_app,
            mirror,
            open_call,
            show_calls,
            quit,
            show,
            qr,
            add,
            prefs,
            about,
            retry,
            select,
            app_settings,
            send_files,
            send_clipboard,
            copy_phone_clipboard,
            open_folder,
            open_file,
        ]);
        self.set_accels_for_action("app.quit", &["<Control>q"]);
        self.set_accels_for_action("app.preferences", &["<Control>comma"]);
        self.set_accels_for_action("app.pairing-qr", &["<Control>n"]);
        self.set_accels_for_action("window.close", &["<Control>w"]);
    }

    fn setup_backend(&self) {
        let (tx, rx) = async_channel::unbounded::<BackendEvent>();
        *self.imp().events.borrow_mut() = Some(rx.clone());

        let app = self.clone();
        glib::spawn_future_local(async move {
            let backend: Arc<dyn Backend> = if app.is_mock() {
                #[cfg(feature = "mock")]
                {
                    info!("using in-process mock daemon");
                    crate::backend::mock::MockBackend::new(tx)
                }
                #[cfg(not(feature = "mock"))]
                {
                    eprintln!("tether: --mock requires building with `--features mock`");
                    app.quit();
                    return;
                }
            } else {
                match crate::backend::dbus::DbusBackend::connect(tx).await {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!("tether: cannot connect to the session bus: {e}");
                        app.quit();
                        return;
                    }
                }
            };
            if app.imp().backend.set(backend).is_err() {
                warn!("backend already initialised");
            }
            if let Some(win) = app.imp().window.borrow().as_ref() {
                win.backend_ready();
            }
            app.run_event_loop(rx).await;
        });
    }

    async fn run_event_loop(&self, rx: crate::backend::EventReceiver) {
        while let Ok(ev) = rx.recv().await {
            self.handle_event(ev);
        }
        info!("backend event channel closed");
    }

    // ---------------------------------------------------------------------
    // Event handling
    // ---------------------------------------------------------------------

    fn handle_event(&self, ev: BackendEvent) {
        let imp = self.imp();
        match ev {
            BackendEvent::DaemonAvailable { info, devices } => {
                *imp.daemon_info.borrow_mut() = Some(info);
                imp.daemon_available.set(true);
                // Windows bound to the old device objects are stale now.
                self.call_ui().close_all();
                self.mirror_ui().close_all();
                self.enhance_ui().close_all();
                self.close_webcam_dialog();
                self.replace_devices(devices);
                self.with_window(|w| w.set_daemon_available(true));
                self.refresh_preferences();
                self.update_tray();
                self.open_pending_mirror();
                if imp.pending_qr.replace(false) {
                    self.show_pairing_qr();
                }
            }
            BackendEvent::DaemonUnavailable => {
                imp.daemon_available.set(false);
                *imp.daemon_info.borrow_mut() = None;
                self.call_ui().close_all();
                self.mirror_ui().close_all();
                self.enhance_ui().close_all();
                self.close_webcam_dialog();
                // A `--mirror` launch without the service: say so in the
                // main window instead of waiting invisibly.
                let pending_app = imp.pending_app.borrow_mut().take().is_some();
                if imp.pending_mirror.borrow_mut().take().is_some() || pending_app {
                    self.present_window();
                    imp.mirror_hold.borrow_mut().take();
                }
                self.devices().remove_all();
                self.with_window(|w| w.set_daemon_available(false));
                self.refresh_preferences();
                self.update_tray();
            }
            BackendEvent::DaemonChanged(info) => {
                *imp.daemon_info.borrow_mut() = Some(info);
                self.daemon_info_changed();
            }
            BackendEvent::DeviceAdded(snap) => {
                let id = snap.id.clone();
                let dev = match self.device_by_id(&id) {
                    Some(d) => {
                        d.update(snap);
                        d
                    }
                    None => {
                        let d = DeviceObject::new(snap);
                        self.devices().append(&d);
                        d
                    }
                };
                self.fetch_device_data(&dev);
                self.with_window(|w| w.device_changed(&dev));
                self.call_ui().calls_changed(self, &dev);
                self.update_tray();
                self.open_pending_mirror();
            }
            BackendEvent::DeviceRemoved(id) => {
                self.call_ui().close_device(&id);
                self.mirror_ui().close_device(&id);
                self.enhance_ui().close_device(&id);
                let store = self.devices();
                for i in 0..store.n_items() {
                    if store
                        .item(i)
                        .and_downcast::<DeviceObject>()
                        .is_some_and(|d| d.id() == id)
                    {
                        store.remove(i);
                        break;
                    }
                }
                self.with_window(|w| w.device_removed(&id));
                self.update_tray();
            }
            BackendEvent::DeviceChanged(snap) => {
                if let Some(dev) = self.device_by_id(&snap.id) {
                    let old = dev.snapshot();
                    dev.update(snap);
                    let new = dev.snapshot();
                    if (new.connected && !old.connected)
                        || (new.paired && !old.paired)
                        || old.capabilities != new.capabilities
                    {
                        self.fetch_device_data(&dev);
                    }
                    if old.connected && !new.connected {
                        // Playback state is meaningless without a session.
                        dev.set_media_sessions(Vec::new());
                    }
                    self.with_window(|w| w.device_changed(&dev));
                    if old.calls != new.calls || old.capabilities != new.capabilities {
                        self.call_ui().calls_changed(self, &dev);
                    }
                } else {
                    let dev = DeviceObject::new(snap);
                    self.devices().append(&dev);
                    self.fetch_device_data(&dev);
                    self.with_window(|w| w.device_changed(&dev));
                }
                self.update_tray();
            }
            BackendEvent::NotificationPosted {
                device_id,
                notification,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.upsert_notification(notification);
                }
            }
            BackendEvent::NotificationRemoved { device_id, key } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.remove_notification(&key);
                }
            }
            BackendEvent::ReplyRequested { device_id, key } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    if let Some(thread_id) = key.strip_prefix("thread:") {
                        // The daemon's own message notification (docs/reference/dbus-api.md):
                        // open that conversation's composer.
                        self.open_thread(&dev, thread_id);
                    } else if dev.find_notification(&key).is_none()
                        && dev.find_conversation(&key).is_some()
                    {
                        self.open_thread(&dev, &key);
                    } else {
                        let win = self.present_window();
                        win.focus_reply(&dev, &key);
                    }
                }
            }
            BackendEvent::MessageReplyRequested {
                device_id,
                thread_id,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    self.open_thread(&dev, &thread_id);
                }
            }
            BackendEvent::PairingFinished {
                device_id,
                success,
                reason,
            } => {
                // Translators: stands for the name of a device that is not
                // known, in sentences like "Paired with {device}".
                let name = self
                    .device_by_id(&device_id)
                    .map(|d| d.name())
                    .unwrap_or_else(|| gettext("the other device"));
                if let Some(qr) = self.qr_dialog() {
                    qr.close();
                }
                let win = self.present_window();
                if success {
                    win.toast(&pairing_success(&name));
                } else {
                    let failure = pairing_failure(&name, &reason);
                    if failure.brief {
                        win.toast(&failure.text);
                    } else {
                        win.show_pairing_failure(&failure);
                    }
                }
                if let Some(dev) = self.device_by_id(&device_id) {
                    win.device_changed(&dev);
                    if success {
                        win.select_device(&dev);
                    }
                }
            }
            BackendEvent::QrPairingStarted { device_id } => {
                let name = self
                    .device_by_id(&device_id)
                    .map(|d| d.name())
                    .unwrap_or_default();
                if let Some(qr) = self.qr_dialog() {
                    qr.set_pairing_started(&name);
                }
            }
            BackendEvent::FileOffered {
                device_id,
                transfer_id,
                files,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    self.show_file_offer(&dev, &transfer_id, &files);
                }
            }
            BackendEvent::ConversationsChanged { device_id } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    self.schedule_conversations_refresh(&dev);
                }
            }
            BackendEvent::MessageAdded { device_id, message } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    let open = self
                        .window()
                        .and_then(|w| w.visible_thread(&dev))
                        .is_some_and(|t| t == message.thread_id);
                    if !dev.apply_message(&message, open) {
                        self.schedule_conversations_refresh(&dev);
                    }
                    dev.emit_message_added(&message);
                    self.update_tray();
                }
            }
            BackendEvent::MessageRemoved {
                device_id,
                message_id,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_message_removed(&message_id);
                    self.schedule_conversations_refresh(&dev);
                }
            }
            BackendEvent::MessageSendResult {
                device_id,
                request_id,
                ok,
                error,
                message_id,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_send_result(&request_id, ok, &error, &message_id);
                    if !ok {
                        self.toast(&if error.is_empty() {
                            gettext("Message could not be sent")
                        } else {
                            gettext_f("Message could not be sent: {error}", &[("error", &error)])
                        });
                    }
                }
            }
            BackendEvent::AttachmentReady {
                device_id,
                part_id,
                path,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_attachment_ready(&part_id, &path);
                }
            }
            BackendEvent::ContactsChanged { device_id } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.invalidate_contacts();
                }
            }
            BackendEvent::MediaSessionsChanged {
                device_id,
                sessions,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.set_media_sessions(sessions);
                }
            }
            BackendEvent::VolumesChanged { device_id, volumes } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.set_volumes(volumes);
                }
            }
            BackendEvent::ClipboardReceived { device_id, text } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    self.clipboard().on_received(self, &dev, &text);
                    dev.emit_clipboard_received(&text);
                }
            }
            BackendEvent::ShareReceived {
                device_id,
                text,
                url,
                open,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    self.handle_share(&dev, &text, &url, open);
                }
            }
            BackendEvent::TransferUpdated {
                device_id,
                transfer,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    let failed = transfer.state == crate::backend::TransferState::Failed;
                    let error = transfer.error.clone();
                    let title = transfer.title();
                    let obj = dev.upsert_transfer(transfer);
                    dev.emit_transfer_updated(&obj);
                    if failed {
                        self.toast(&if error.is_empty() {
                            // Translators: {name} is the name of a file, or
                            // a phrase like "3 files".
                            gettext_f("Transfer of {name} failed", &[("name", &title)])
                        } else {
                            // Translators: {name} is the name of a file, or
                            // a phrase like "3 files".
                            gettext_f(
                                "Transfer of {name} failed: {error}",
                                &[("name", &title), ("error", &error)],
                            )
                        });
                    }
                }
            }
            BackendEvent::FileReceived { device_id, path } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    self.notify_file_received(&dev, &path);
                    dev.emit_file_received(&path);
                }
            }
            BackendEvent::MediaItemsChanged { device_id } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_media_items_changed();
                }
            }
            BackendEvent::ThumbnailReady {
                device_id,
                id,
                path,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_thumbnail_ready(&id, &path);
                }
            }
            BackendEvent::MediaFetched {
                device_id,
                request_id,
                id,
                path,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_media_fetched(&request_id, &id, &path);
                }
            }
            BackendEvent::MediaDeleted {
                device_id,
                request_id,
                deleted,
                failed,
                needs_confirmation,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_media_deleted(&request_id, &deleted, &failed, needs_confirmation);
                }
            }
            BackendEvent::MediaFetchFailed {
                device_id,
                id,
                error,
                ..
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_media_fetch_failed(&id, &error);
                }
            }
            BackendEvent::SaveMediaProgress {
                device_id,
                progress,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_save_media_progress(progress);
                }
            }
            BackendEvent::SaveMediaFinished { device_id, result } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_save_media_finished(result);
                }
            }
            BackendEvent::CallStateChanged { device_id, calls } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.set_calls(calls);
                    self.call_ui().calls_changed(self, &dev);
                }
            }
            BackendEvent::IncomingCall { device_id, call } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    self.call_ui().incoming(self, &dev, &call);
                }
            }
            BackendEvent::CallCommandFailed {
                device_id,
                request_id,
                error,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_call_command_failed(&request_id, &error);
                }
                // A question about the SIM is answered with the chooser
                // (see `dial`).
                if dial_sim_error(&error).is_none() {
                    self.toast(&if error.is_empty() {
                        gettext("The phone could not carry out the call command")
                    } else {
                        gettext_f("Call failed: {error}", &[("error", &error)])
                    });
                }
            }
            BackendEvent::CallLogChanged { device_id } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_call_log_changed();
                }
            }
            BackendEvent::BluetoothPairing {
                device_id,
                stage,
                detail,
            } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_bluetooth_pairing(stage.as_str(), &detail);
                    self.call_ui().bluetooth_pairing(self, &dev, stage, &detail);
                }
            }
            BackendEvent::CallBackRequested { device_id, number } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    self.show_calls_tab(&dev, Some(&number));
                }
            }
            BackendEvent::AppsChanged { device_id } => {
                if let Some(dev) = self.device_by_id(&device_id) {
                    dev.emit_apps_changed();
                }
            }
            BackendEvent::AdbPairingChanged { stage, detail } => {
                self.enhance_ui().pairing_changed(stage, &detail);
            }
            BackendEvent::MirrorEnded {
                device_id,
                mirror_id,
                reason,
            } => {
                self.mirror_ui()
                    .mirror_ended(&device_id, &mirror_id, &reason);
            }
        }
    }

    fn replace_devices(&self, snaps: Vec<DeviceSnapshot>) {
        let store = self.devices();
        // Keep existing objects (and their notification lists) where possible.
        let mut keep: Vec<DeviceObject> = Vec::with_capacity(snaps.len());
        for snap in snaps {
            let dev = match self.device_by_id(&snap.id) {
                Some(d) => {
                    d.update(snap);
                    d
                }
                None => DeviceObject::new(snap),
            };
            keep.push(dev);
        }
        store.splice(0, store.n_items(), &keep);
        for dev in &keep {
            self.fetch_device_data(dev);
            self.with_window(|w| w.device_changed(dev));
        }
    }

    /// Pull the current notification list for a device.
    pub fn fetch_notifications(&self, dev: &DeviceObject) {
        let backend = self.backend();
        let dev = dev.clone();
        glib::spawn_future_local(async move {
            match backend.get_notifications(&dev.id()).await {
                Ok(list) => dev.set_notifications(list),
                Err(e) => warn!(device = %dev.id(), "GetNotifications failed: {e}"),
            }
        });
    }

    /// Pull everything the device page shows from the daemon: notifications
    /// when connected, and the cached M2 data (threads, transfers, media,
    /// volumes) for paired devices whose peer advertises the capability.
    pub fn fetch_device_data(&self, dev: &DeviceObject) {
        let snap = dev.snapshot();
        if snap.connected {
            self.fetch_notifications(dev);
        }
        if !snap.paired {
            return;
        }
        if snap.has_capability("messages") {
            self.fetch_conversations(dev);
        }
        if snap.has_capability("files") {
            let backend = self.backend();
            let dev = dev.clone();
            glib::spawn_future_local(async move {
                match backend.get_transfers(&dev.id()).await {
                    Ok(list) => dev.set_transfers(list),
                    Err(e) => warn!(device = %dev.id(), "GetTransfers failed: {e}"),
                }
            });
        }
        if snap.connected && snap.has_capability("media") {
            let backend = self.backend();
            let dev = dev.clone();
            glib::spawn_future_local(async move {
                match backend.get_media_sessions(&dev.id()).await {
                    Ok(list) => dev.set_media_sessions(list),
                    Err(e) => warn!(device = %dev.id(), "GetMediaSessions failed: {e}"),
                }
            });
        }
        if snap.connected && snap.has_capability("volume") {
            let backend = self.backend();
            let dev = dev.clone();
            glib::spawn_future_local(async move {
                match backend.get_volumes(&dev.id()).await {
                    Ok(list) => dev.set_volumes(list),
                    Err(e) => warn!(device = %dev.id(), "GetVolumes failed: {e}"),
                }
            });
        }
    }

    /// `GetConversations(0, 0)` → device store.
    pub fn fetch_conversations(&self, dev: &DeviceObject) {
        let backend = self.backend();
        let dev = dev.clone();
        let app = self.clone();
        glib::spawn_future_local(async move {
            match backend.get_conversations(&dev.id(), 0, 0).await {
                Ok(list) => {
                    dev.set_conversations(list);
                    dev.emit_conversations_changed();
                    app.update_tray();
                }
                Err(e) => warn!(device = %dev.id(), "GetConversations failed: {e}"),
            }
        });
    }

    /// Coalesce bursts of `ConversationsChanged` into one re-fetch.
    fn schedule_conversations_refresh(&self, dev: &DeviceObject) {
        if !self
            .imp()
            .conv_refresh_pending
            .borrow_mut()
            .insert(dev.id())
        {
            return;
        }
        let app = self.clone();
        let dev = dev.clone();
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            app.imp()
                .conv_refresh_pending
                .borrow_mut()
                .remove(&dev.id());
            if app.daemon_available() {
                app.fetch_conversations(&dev);
            }
        });
    }

    fn with_window(&self, f: impl FnOnce(&TetherWindow)) {
        if let Some(w) = self.imp().window.borrow().as_ref() {
            f(w);
        }
    }

    fn refresh_preferences(&self) {
        if let Some(p) = self
            .imp()
            .preferences
            .borrow()
            .as_ref()
            .and_then(|w| w.upgrade())
        {
            p.refresh();
        }
    }

    fn qr_dialog(&self) -> Option<QrDialog> {
        self.imp()
            .qr_dialog
            .borrow()
            .as_ref()
            .and_then(|w| w.upgrade())
    }

    // ---------------------------------------------------------------------
    // Files, shares, clipboard
    // ---------------------------------------------------------------------

    /// Multi-file chooser → `SendFiles`.
    pub fn pick_and_send_files(&self, dev: &DeviceObject) {
        let win = self.present_window();
        let dialog = gtk::FileDialog::builder()
            // Translators: title of a file chooser; {device} is the name of a phone.
            .title(gettext_f(
                "Send files to {device}",
                &[("device", &dev.name())],
            ))
            .modal(true)
            .build();
        let app = self.clone();
        let dev = dev.clone();
        glib::spawn_future_local(async move {
            match dialog.open_multiple_future(Some(&win)).await {
                Ok(files) => {
                    let paths: Vec<PathBuf> = (0..files.n_items())
                        .filter_map(|i| files.item(i).and_downcast::<gio::File>())
                        .filter_map(|f| f.path())
                        .collect();
                    app.send_files(&dev, paths);
                }
                Err(e) => {
                    if !e.matches(gtk::DialogError::Dismissed)
                        && !e.matches(gtk::DialogError::Cancelled)
                    {
                        warn!("file dialog: {e}");
                    }
                }
            }
        });
    }

    /// `SendFiles(paths)` with user feedback.
    pub fn send_files(&self, dev: &DeviceObject, paths: Vec<PathBuf>) {
        let paths: Vec<String> = paths
            .into_iter()
            .filter(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if paths.is_empty() {
            self.toast(&gettext(
                "Nothing to send: only regular files can be transferred",
            ));
            return;
        }
        if !dev.connected() {
            // Translators: {device} is the name of a phone.
            self.toast(&gettext_f(
                "{device} is not connected",
                &[("device", &dev.name())],
            ));
            return;
        }
        if !dev.has_capability("files") {
            // Translators: {device} is the name of a phone.
            self.toast(&gettext_f(
                "{device} does not support file transfers",
                &[("device", &dev.name())],
            ));
            return;
        }
        let backend = self.backend();
        let app = self.clone();
        let dev = dev.clone();
        let n = paths.len();
        glib::spawn_future_local(async move {
            match backend.send_files(&dev.id(), &paths).await {
                Ok(_) => {
                    app.toast(&if n == 1 {
                        // Translators: {name} is the name of a file,
                        // {device} the name of a phone.
                        gettext_f(
                            "Sending {name} to {device}",
                            &[
                                ("name", &util::file_name(&paths[0])),
                                ("device", &dev.name()),
                            ],
                        )
                    } else {
                        // Translators: {n} is a number of files (two or
                        // more), {device} the name of a phone.
                        ngettext_f(
                            "Sending {n} file to {device}",
                            "Sending {n} files to {device}",
                            n as u64,
                            &[("n", &n), ("device", &dev.name())],
                        )
                    });
                    app.with_window(|w| w.show_files_tab(&dev));
                }
                Err(e) => app.toast(&gettext_f(
                    "Could not send files: {error}",
                    &[("error", &e)],
                )),
            }
        });
    }

    fn show_file_offer(&self, dev: &DeviceObject, transfer_id: &str, files: &[OfferedFile]) {
        let win = self.present_window();
        FileOfferDialog::build(dev, transfer_id, files).present(Some(&win));
    }

    fn notify_file_received(&self, dev: &DeviceObject, path: &str) {
        let name = util::file_name(path);
        let visible = self.window().is_some_and(|w| w.is_visible());
        if visible {
            let toast = adw::Toast::builder()
                // Translators: {name} is the name of a file, {device} the
                // name of a phone.
                .title(gettext_f(
                    "Received {name} from {device}",
                    &[("name", &name), ("device", &dev.name())],
                ))
                .button_label(gettext("Open folder"))
                .action_name("app.open-folder")
                .action_target(&path.to_variant())
                .timeout(8)
                .build();
            self.add_toast(toast);
        } else {
            // Translators: title of a notification; {device} is the name of a phone.
            let n = gio::Notification::new(&gettext_f(
                "File received from {device}",
                &[("device", &dev.name())],
            ));
            n.set_body(Some(&name));
            n.set_icon(&gio::ThemedIcon::new("document-save-symbolic"));
            n.add_button_with_target_value(
                &gettext("Open folder"),
                "app.open-folder",
                Some(&path.to_variant()),
            );
            // Translators: button of a notification about a received file: open the file.
            n.add_button_with_target_value(
                &gettext("Open"),
                "app.open-file",
                Some(&path.to_variant()),
            );
            n.set_default_action_and_target_value(
                "app.select-device",
                Some(&dev.id().to_variant()),
            );
            self.send_notification(Some(&format!("file-{path}")), &n);
        }
    }

    fn handle_share(&self, dev: &DeviceObject, text: &str, url: &str, open: bool) {
        if open && !url.is_empty() {
            let launcher = gtk::UriLauncher::new(url);
            let win = self.window();
            let url = url.to_owned();
            let app = self.clone();
            glib::spawn_future_local(async move {
                if let Err(e) = launcher.launch_future(win.as_ref()).await {
                    warn!(url, "cannot open shared URL: {e}");
                    // Translators: {url} is a web address shared by the phone.
                    app.toast(&gettext_f(
                        "Could not open {url}: {error}",
                        &[("url", &url), ("error", &e)],
                    ));
                }
            });
            return;
        }
        let content = if url.is_empty() { text } else { url };
        if content.is_empty() {
            return;
        }
        let toast = adw::Toast::builder()
            // Translators: {device} is the name of a phone, {text} the start
            // of the text or the web address it shared.
            .title(gettext_f(
                "{device} shared: {text}",
                &[
                    ("device", &dev.name()),
                    ("text", &crate::clipboard::preview(content)),
                ],
            ))
            .button_label(gettext("Copy"))
            .timeout(10)
            .build();
        let content = content.to_owned();
        let app = self.clone();
        toast.connect_button_clicked(move |_| {
            if ClipboardSync::set_text(&content) {
                app.toast(&gettext("Copied to the clipboard"));
            }
        });
        self.present_window();
        self.add_toast(toast);
    }

    /// Open a thread in the Messages tab and focus the composer.
    pub fn open_thread(&self, dev: &DeviceObject, thread_id: &str) {
        let win = self.present_window();
        win.open_thread(dev, thread_id);
    }

    /// Open the thread with `number`, or a new message to it.
    pub fn message_number(&self, dev: &DeviceObject, number: &str) {
        if !dev.has_capability("messages") {
            // Translators: {device} is the name of a phone.
            self.toast(&gettext_f(
                "{device} does not support messages",
                &[("device", &dev.name())],
            ));
            return;
        }
        match dev.find_conversation_by_addresses(&[number.to_owned()]) {
            Some(conv) => self.open_thread(dev, &conv.thread_id()),
            None => {
                let win = self.present_window();
                win.compose_to(dev, number);
            }
        }
    }

    // ---------------------------------------------------------------------
    // Calls
    // ---------------------------------------------------------------------

    /// Show the device's Calls tab, optionally with `number` in the dialer.
    pub fn show_calls_tab(&self, dev: &DeviceObject, number: Option<&str>) {
        let win = self.present_window();
        win.show_calls_tab(dev, number);
    }

    /// Present the in-call window for a device.
    pub fn open_in_call(&self, dev: &DeviceObject) {
        self.call_ui().open_in_call(self, dev);
    }

    /// `Dial(number, sub_id)`; `done(ok)` runs once the daemon accepted or
    /// refused the request (a later `CallCommandFailed` is toasted). A
    /// negative `sub_id` sends no SIM and the phone uses its default. When
    /// the phone wants a SIM to be chosen (`choose_sim`), or no longer has
    /// the one that was sent (`unknown_sim`), a chooser is shown and the call
    /// is placed with the answer.
    pub fn dial(
        &self,
        dev: &DeviceObject,
        number: &str,
        sub_id: i32,
        done: impl FnOnce(bool) + 'static,
    ) {
        // The phone may be asked about the SIM twice: once for the SIM that
        // was sent, once for the one chosen after that.
        self.dial_inner(dev, number, sub_id, 2, Box::new(done));
    }

    fn dial_inner(
        &self,
        dev: &DeviceObject,
        number: &str,
        sub_id: i32,
        sim_questions_left: u8,
        done: Box<dyn FnOnce(bool)>,
    ) {
        let snap = dev.snapshot();
        if !snap.connected {
            // Translators: {device} is the name of a phone.
            self.toast(&gettext_f(
                "{device} is not connected",
                &[("device", &snap.name)],
            ));
            done(false);
            return;
        }
        // A log entry's SIM may no longer be in the phone: the phone decides.
        let sub_id = usable_sub_id(&snap.sims, sub_id);
        let backend = self.backend();
        let app = self.clone();
        let dev = dev.clone();
        let number = number.trim().to_owned();
        glib::spawn_future_local(async move {
            match backend.dial(&dev.id(), &number, sub_id).await {
                Ok(request_id) => {
                    app.call_ui().dial_started(&app, &dev);
                    done(true);
                    app.watch_for_sim_question(&dev, &request_id, &number, sim_questions_left);
                }
                Err(e) => match dial_sim_error(&e.to_string()) {
                    Some(question) if sim_questions_left > 0 => {
                        app.answer_sim_question(
                            &dev,
                            &number,
                            question,
                            sim_questions_left - 1,
                            done,
                        );
                    }
                    Some(question) => {
                        app.toast(&sim_question_failure(question));
                        done(false);
                    }
                    None => {
                        app.toast(&gettext_f(
                            "Could not place the call: {error}",
                            &[("error", &e)],
                        ));
                        done(false);
                    }
                },
            }
        });
    }

    /// The phone may refuse an accepted `Dial` a moment later
    /// (`CallCommandFailed`) because of its SIM: answer that like a refusal
    /// of the call itself. The watch ends with the first failure of this
    /// request, or after half a minute.
    fn watch_for_sim_question(
        &self,
        dev: &DeviceObject,
        request_id: &str,
        number: &str,
        sim_questions_left: u8,
    ) {
        let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
        let app = self.clone();
        let (request_id, number) = (request_id.to_owned(), number.to_owned());
        let slot = handler.clone();
        let id = dev.connect_call_command_failed(move |dev, failed_id, error| {
            if failed_id != request_id {
                return;
            }
            if let Some(id) = slot.borrow_mut().take() {
                dev.disconnect(id);
            }
            match dial_sim_error(error) {
                Some(question) if sim_questions_left > 0 => app.answer_sim_question(
                    dev,
                    &number,
                    question,
                    sim_questions_left - 1,
                    Box::new(|_| {}),
                ),
                Some(question) => app.toast(&sim_question_failure(question)),
                None => {}
            }
        });
        *handler.borrow_mut() = Some(id);
        let dev = dev.clone();
        glib::timeout_add_local_once(Duration::from_secs(30), move || {
            if let Some(id) = handler.borrow_mut().take() {
                dev.disconnect(id);
            }
        });
    }

    /// The phone refused a call because of its SIM. `choose_sim`: ask which
    /// SIM. `unknown_sim`: read the SIM list again, then ask; with fewer
    /// than two SIMs left, call again without a SIM.
    fn answer_sim_question(
        &self,
        dev: &DeviceObject,
        number: &str,
        question: DialSimError,
        sim_questions_left: u8,
        done: Box<dyn FnOnce(bool)>,
    ) {
        let app = self.clone();
        let dev = dev.clone();
        let number = number.to_owned();
        glib::spawn_future_local(async move {
            // Our SIM list is out of date when the phone lacks a SIM we
            // sent, or asks for a choice we cannot offer.
            if question == DialSimError::UnknownSim || dev.snapshot().sims.len() < 2 {
                match app.backend().list_devices().await {
                    Ok(list) => {
                        if let Some(snap) = list.into_iter().find(|d| d.id == dev.id()) {
                            dev.update(snap);
                        }
                    }
                    Err(e) => warn!(device = %dev.id(), "re-reading the SIM list failed: {e}"),
                }
            }
            if dev.snapshot().sims.len() >= 2 {
                app.choose_sim_and_dial(&dev, &number, question, sim_questions_left, done);
            } else if question == DialSimError::UnknownSim {
                app.dial_inner(&dev, &number, DEFAULT_SIM, sim_questions_left, done);
            } else {
                app.toast(&sim_question_failure(question));
                done(false);
            }
        });
    }

    /// "Which SIM?" for a call the phone would not place.
    fn choose_sim_and_dial(
        &self,
        dev: &DeviceObject,
        number: &str,
        question: DialSimError,
        sim_questions_left: u8,
        done: Box<dyn FnOnce(bool)>,
    ) {
        let snap = dev.snapshot();
        let win = self.present_window();
        let body = match question {
            // Translators: {device} is the name of a phone, {number} the
            // phone number that is called.
            DialSimError::ChooseSim => gettext_f(
                "{device} has more than one SIM and no default for calls. The call to {number} is placed with the SIM you choose.",
                &[("device", &snap.name), ("number", &number)],
            ),
            // Translators: {device} is the name of a phone, {number} the
            // phone number that is called.
            DialSimError::UnknownSim => gettext_f(
                "The SIM chosen for this call is no longer in {device}. The call to {number} is placed with the SIM you choose.",
                &[("device", &snap.name), ("number", &number)],
            ),
        };
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Choose a SIM for this call"))
            .body(body)
            .close_response("cancel")
            .build();
        dialog.add_response("cancel", &gettext("Cancel"));
        for (i, sim) in snap.sims.iter().enumerate() {
            // An underscore in a response label marks a mnemonic.
            dialog.add_response(
                &sim.sub_id.to_string(),
                &sim_choice_label(&snap.sims, i).replace('_', "__"),
            );
        }
        let app = self.clone();
        let dev = dev.clone();
        let number = number.to_owned();
        let done = RefCell::new(Some(done));
        dialog.connect_response(None, move |_, response| {
            let Some(done) = done.borrow_mut().take() else {
                return;
            };
            match response.parse::<i32>() {
                Ok(sub_id) => {
                    // The dialer starts on this SIM from now on.
                    let id = dev.id();
                    app.update_config(|c| {
                        c.call_sim.insert(id, sub_id);
                    });
                    app.dial_inner(&dev, &number, sub_id, sim_questions_left, done);
                }
                Err(_) => done(false),
            }
        });
        dialog.present(Some(&win));
    }

    /// `AnswerCall`, then route the audio to `target` when the daemon's
    /// automatic routing (`CallAudioOnPc`) would not already do it.
    pub fn answer_call(
        &self,
        dev: &DeviceObject,
        call_id: &str,
        target: Option<AudioTarget>,
        done: impl FnOnce(bool) + 'static,
    ) {
        self.call_ui().answered_here(dev, call_id);
        let auto_pc = self.daemon_info().is_some_and(|i| i.call_audio_on_pc)
            && dev.bt_state_enum() == BtState::Connected;
        let route = match target {
            Some(AudioTarget::Pc) if !auto_pc => Some(AudioTarget::Pc),
            Some(AudioTarget::Phone) if auto_pc => Some(AudioTarget::Phone),
            Some(AudioTarget::Speaker) => Some(AudioTarget::Speaker),
            _ => None,
        };
        let backend = self.backend();
        let app = self.clone();
        let dev_id = dev.id();
        let call_id = call_id.to_owned();
        glib::spawn_future_local(async move {
            match backend.answer_call(&dev_id, &call_id).await {
                Ok(()) => {
                    done(true);
                    if let Some(t) = route {
                        // Give the phone a moment to make the call active.
                        glib::timeout_future(Duration::from_millis(700)).await;
                        if let Err(e) = backend.set_call_audio(&dev_id, &call_id, t).await {
                            app.toast(&gettext_f(
                                "Could not switch the call audio: {error}",
                                &[("error", &e)],
                            ));
                        }
                    }
                }
                Err(e) => {
                    app.toast(&gettext_f(
                        "Could not answer the call: {error}",
                        &[("error", &e)],
                    ));
                    done(false);
                }
            }
        });
    }

    /// "Set up call audio": `PairBluetooth()` with the progress dialog.
    pub fn start_bluetooth_pairing(&self, dev: &DeviceObject) {
        let dialog = self.call_ui().present_pairing(self, dev);
        if dialog.can_start() {
            dialog.start();
        }
    }

    // ---------------------------------------------------------------------
    // Phone screen (enhanced tier)
    // ---------------------------------------------------------------------

    /// Daemon properties changed: preferences, the "Phone screen" rows and
    /// an open wizard depend on `AdbState`.
    fn daemon_info_changed(&self) {
        self.refresh_preferences();
        self.with_window(|w| w.refresh_update_banner());
        self.enhance_ui().daemon_changed();
        if let Some(d) = self.webcam_dialog() {
            d.refresh();
        }
        let store = self.devices();
        for dev in (0..store.n_items()).filter_map(|i| store.item(i).and_downcast::<DeviceObject>())
        {
            self.with_window(|w| w.device_changed(&dev));
            // The webcam rows also show the machine's virtual camera state.
            dev.emit_webcam_changed();
        }
    }

    /// Open the set-up wizard from its first page.
    pub fn show_enhanced_setup(&self, dev: &DeviceObject) {
        self.show_enhanced_wizard(dev, WizardStart::Intro);
    }

    pub fn show_enhanced_wizard(&self, dev: &DeviceObject, start: WizardStart) {
        self.enhance_ui().present(self, dev, start);
    }

    /// Open (or present) the phone-screen window. `screen_off = None` uses
    /// the preference.
    pub fn open_mirror(&self, dev: &DeviceObject, screen_off: Option<bool>) {
        let screen_off = screen_off.unwrap_or_else(|| self.config().mirror_screen_off);
        self.mirror_ui()
            .open(self, dev, MirrorTarget::Screen, screen_off);
    }

    // ---------------------------------------------------------------------
    // Apps and phone audio (M4.2)
    // ---------------------------------------------------------------------

    /// Open one phone app in its own window (or present the window it
    /// already has). Explains itself, and offers the set-up, when the phone
    /// screen is not ready for that.
    pub fn open_app(&self, dev: &DeviceObject, info: &AppInfo) {
        let snap = dev.snapshot();
        if let Err(block) = app_window_block(&snap) {
            let win = self.present_window();
            win.toast(&block.text());
            if block == AppWindowBlock::NeedsSetUp {
                self.show_enhanced_setup(dev);
            }
            return;
        }
        let (id, package) = (dev.id(), info.package.clone());
        self.update_config(|c| push_recent(c.app_recents.entry(id).or_default(), &package));
        self.mirror_ui()
            .open(self, dev, MirrorTarget::App(info.clone()), false);
        // The launcher puts recently opened apps first.
        dev.emit_apps_changed();
    }

    /// `tether --app <device> <package>` and the `app.open-app` action: the
    /// device id may be abbreviated to a unique prefix.
    fn open_app_by_id(&self, device: &str, package: &str) {
        let Some(dev) = self.device_by_id_prefix(device) else {
            if self.daemon_available() {
                warn!(device, "--app: no such device");
                // Translators: title of a notification about a phone app
                // that could not be opened.
                let n = gio::Notification::new(&gettext("Phone app"));
                // Translators: {id} is the device id that was given on the
                // command line.
                n.set_body(Some(&gettext_f(
                    "Tetheron does not know a device “{id}”.",
                    &[("id", &device)],
                )));
                self.send_notification(Some("app-unknown-device"), &n);
                self.imp().mirror_hold.borrow_mut().take();
            } else {
                // The device list has not arrived yet.
                *self.imp().pending_app.borrow_mut() = Some(AppLaunch {
                    device: device.to_owned(),
                    package: package.to_owned(),
                });
            }
            return;
        };
        // The label and icon come from the app list; a package the list does
        // not know is still tried under its package name.
        let backend = self.backend();
        let app = self.clone();
        let package = package.to_owned();
        glib::spawn_future_local(async move {
            let info = match backend.get_apps(&dev.id()).await {
                Ok(list) => list.into_iter().find(|a| a.package == package),
                Err(e) => {
                    warn!(device = %dev.id(), "GetApps failed: {e}");
                    None
                }
            }
            .unwrap_or_else(|| AppInfo {
                package: package.clone(),
                ..Default::default()
            });
            app.open_app(&dev, &info);
            app.imp().mirror_hold.borrow_mut().take();
        });
    }

    /// `StartApp(package)`: open the app on the phone's own screen.
    pub fn start_app_on_phone(&self, dev: &DeviceObject, info: &AppInfo) {
        let backend = self.backend();
        let app = self.clone();
        let dev = dev.clone();
        let info = info.clone();
        glib::spawn_future_local(async move {
            match backend.start_app(&dev.id(), &info.package).await {
                // Translators: {app} is the name of a phone app, {device}
                // the name of the phone.
                Ok(()) => app.toast(&gettext_f(
                    "Opened {app} on {device}",
                    &[("app", &info.title()), ("device", &dev.name())],
                )),
                // Translators: {app} is the name of a phone app.
                Err(e) => app.toast(&gettext_f(
                    "Could not open {app}: {error}",
                    &[("app", &info.title()), ("error", &e)],
                )),
            }
        });
    }

    /// Write the `PhoneAudio` property.
    pub fn set_phone_audio(&self, dev: &DeviceObject, on: bool) {
        let backend = self.backend();
        let app = self.clone();
        let id = dev.id();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.set_phone_audio(&id, on).await {
                app.toast(&gettext_f(
                    "Could not switch the phone audio: {error}",
                    &[("error", &e)],
                ));
            }
        });
    }

    // ---------------------------------------------------------------------
    // Phone as webcam (M4.3)
    // ---------------------------------------------------------------------

    fn webcam_dialog(&self) -> Option<WebcamSetupDialog> {
        self.imp()
            .webcam_dialog
            .borrow()
            .as_ref()
            .and_then(|w| w.upgrade())
    }

    fn close_webcam_dialog(&self) {
        if let Some(d) = self.webcam_dialog() {
            d.close_now();
        }
    }

    /// Open the "Virtual camera" dialog. With `pending`, that phone's
    /// webcam is switched on once the virtual camera is ready.
    pub fn show_webcam_setup(&self, pending: Option<&DeviceObject>) {
        let win = self.present_window();
        let dialog = match self.webcam_dialog() {
            Some(d) => d,
            None => {
                let d = WebcamSetupDialog::new();
                *self.imp().webcam_dialog.borrow_mut() = Some(d.downgrade());
                d
            }
        };
        dialog.set_pending(pending);
        dialog.present(Some(&win));
    }

    /// Write the `Webcam` property.
    pub fn set_webcam(&self, dev: &DeviceObject, on: bool) {
        let backend = self.backend();
        let app = self.clone();
        let dev = dev.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.set_webcam(&dev.id(), on).await {
                app.toast(&if on {
                    gettext_f("Could not switch the webcam on: {error}", &[("error", &e)])
                } else {
                    gettext_f("Could not switch the webcam off: {error}", &[("error", &e)])
                });
                // Put the switch back where the daemon has it.
                dev.emit_webcam_changed();
            }
        });
    }

    /// `ConfigureWebcam`: applies to a running webcam at once.
    pub fn configure_webcam(&self, dev: &DeviceObject, config: crate::backend::WebcamConfig) {
        if config.is_empty() {
            return;
        }
        let backend = self.backend();
        let app = self.clone();
        let dev = dev.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.configure_webcam(&dev.id(), config).await {
                app.toast(&gettext_f(
                    "Could not change the camera: {error}",
                    &[("error", &e)],
                ));
                dev.emit_webcam_changed();
            }
        });
    }

    /// Packages of this device with a launcher entry on the desktop.
    pub fn pinned_apps(&self, dev: &DeviceObject) -> Vec<String> {
        pin::data_dir()
            .map(|d| pin::pinned_packages(&d, &dev.id()))
            .unwrap_or_default()
    }

    /// "Pin to desktop" / "Unpin".
    pub fn set_app_pinned(&self, dev: &DeviceObject, info: &AppInfo, pinned: bool) {
        let Some(data) = pin::data_dir() else {
            self.toast(&gettext("This computer has no place for launcher entries"));
            return;
        };
        let result = if pinned {
            let spec = pin::PinSpec {
                label: info.title().to_owned(),
                phone_name: dev.name(),
                device_id: dev.id(),
                package: info.package.clone(),
                exec: pin::exec_command(pin::this_launcher_program(), self.is_mock()),
                icon: None,
            };
            let icon = (!info.icon.is_empty()).then(|| PathBuf::from(&info.icon));
            pin::pin(&data, spec, icon.as_deref()).map(|_| ())
        } else {
            pin::unpin(&data, &dev.id(), &info.package)
        };
        match result {
            // Translators: {app} is the name of a phone app.
            Ok(()) if pinned => self.toast(&gettext_f(
                "{app} is now in this computer's app menu",
                &[("app", &info.title())],
            )),
            // Translators: {app} is the name of a phone app.
            Ok(()) => self.toast(&gettext_f(
                "{app} was removed from the app menu",
                &[("app", &info.title())],
            )),
            Err(e) => self.toast(&gettext_f(
                "Could not update the app menu: {error}",
                &[("error", &e)],
            )),
        }
        dev.emit_apps_changed();
    }

    /// `tether --mirror <id>`: the id may be abbreviated to a unique prefix.
    fn open_mirror_by_id(&self, id: &str, screen_off: bool) {
        match self.device_by_id_prefix(id) {
            Some(dev) => {
                self.open_mirror(&dev, Some(screen_off));
                self.imp().mirror_hold.borrow_mut().take();
            }
            None if self.daemon_available() => {
                warn!(device = id, "--mirror: no such device");
                // Translators: title of a notification about a phone-screen
                // window that could not be opened.
                let n = gio::Notification::new(&gettext("Phone screen"));
                // Translators: {id} is the device id that was given on the
                // command line.
                n.set_body(Some(&gettext_f(
                    "Tetheron does not know a device “{id}”.",
                    &[("id", &id)],
                )));
                self.send_notification(Some("mirror-unknown-device"), &n);
                self.imp().mirror_hold.borrow_mut().take();
            }
            // The device list has not arrived yet.
            None => *self.imp().pending_mirror.borrow_mut() = Some((id.to_owned(), screen_off)),
        }
    }

    fn device_by_id_prefix(&self, id: &str) -> Option<DeviceObject> {
        if let Some(dev) = self.device_by_id(id) {
            return Some(dev);
        }
        if id.is_empty() {
            return None;
        }
        let store = self.devices();
        let mut matches = (0..store.n_items())
            .filter_map(|i| store.item(i).and_downcast::<DeviceObject>())
            .filter(|d| d.id().starts_with(id));
        match (matches.next(), matches.next()) {
            (Some(dev), None) => Some(dev),
            _ => None,
        }
    }

    fn open_pending_mirror(&self) {
        let launch = self.imp().pending_app.borrow_mut().take();
        if let Some(launch) = launch {
            self.open_app_by_id(&launch.device, &launch.package);
        }
        let pending = self.imp().pending_mirror.borrow_mut().take();
        if let Some((id, screen_off)) = pending {
            self.open_mirror_by_id(&id, screen_off);
        }
    }

    // ---------------------------------------------------------------------
    // Window / dialogs
    // ---------------------------------------------------------------------

    /// Create the main window if needed and present it.
    pub fn present_window(&self) -> TetherWindow {
        let existing = self.imp().window.borrow().clone();
        let win = match existing {
            Some(w) => w,
            None => {
                let w = TetherWindow::new(self);
                let cfg = self.config();
                w.set_default_size(cfg.window_width.max(360), cfg.window_height.max(400));
                if cfg.window_maximized {
                    w.maximize();
                }
                let app = self.clone();
                w.connect_close_request(move |w| {
                    let (width, height) = w.default_size();
                    let maximized = w.is_maximized();
                    app.update_config(|c| {
                        c.window_width = width;
                        c.window_height = height;
                        c.window_maximized = maximized;
                    });
                    if app.runs_in_background() {
                        w.set_visible(false);
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                });
                *self.imp().window.borrow_mut() = Some(w.clone());
                w.set_daemon_available(self.daemon_available());
                if self.imp().backend.get().is_some() {
                    w.backend_ready();
                }
                w
            }
        };
        win.present();
        win
    }

    pub fn toast(&self, text: &str) {
        self.with_window(|w| w.toast(text));
    }

    /// Show a prebuilt toast (with button/action) in the window.
    pub fn add_toast(&self, toast: adw::Toast) {
        self.with_window(|w| w.add_toast(toast));
    }

    pub fn show_pairing_qr(&self) {
        let win = self.present_window();
        if self.imp().backend.get().is_none() || !self.daemon_available() {
            // Asked for before the daemon answered (at launch, or while the
            // service is not running): open the dialog once it can work.
            self.imp().pending_qr.set(true);
            return;
        }
        if let Some(existing) = self.qr_dialog() {
            existing.present(Some(&win));
            return;
        }
        let dialog = QrDialog::new();
        *self.imp().qr_dialog.borrow_mut() = Some(dialog.downgrade());
        dialog.present(Some(&win));
    }

    pub fn show_add_address(&self) {
        let win = self.present_window();
        AddAddressDialog::build().present(Some(&win));
    }

    pub fn show_preferences(&self) {
        let win = self.present_window();
        if let Some(existing) = self
            .imp()
            .preferences
            .borrow()
            .as_ref()
            .and_then(|w| w.upgrade())
        {
            existing.present(Some(&win));
            return;
        }
        let dialog = PreferencesDialog::new();
        *self.imp().preferences.borrow_mut() = Some(dialog.downgrade());
        dialog.present(Some(&win));
    }

    fn show_about(&self) {
        let win = self.present_window();
        let about = adw::AboutDialog::builder()
            .application_name("Tetheron")
            .application_icon(APP_ID)
            .developer_name("Tetheron contributors")
            .version(env!("CARGO_PKG_VERSION"))
            .license_type(gtk::License::Gpl30)
            .website("https://github.com/tetheron/tetheron")
            .issue_url("https://github.com/tetheron/tetheron/issues")
            .comments(gettext("Keep your Android phone and your Linux desktop in sync: notifications, messages, calls, photos, files, media and clipboard, over your own network."))
            // Translators: your name(s), one per line; shown in the About dialog.
            .translator_credits(gettext("translator-credits"))
            .build();
        about.present(Some(&win));
    }

    /// "Start service" button on the unavailable page.
    pub fn retry_service(&self) {
        let backend = self.backend();
        let app = self.clone();
        self.with_window(|w| w.set_retrying(true));
        glib::spawn_future_local(async move {
            let res = backend.start_service().await;
            app.with_window(|w| w.set_retrying(false));
            match res {
                Ok(_) => info!("service started"),
                Err(e) => {
                    app.toast(&gettext_f(
                        "Could not start the Tetheron service: {error}",
                        &[("error", &e)],
                    ));
                }
            }
        });
    }

    fn quit_app(&self) {
        #[cfg(feature = "tray")]
        self.stop_tray();
        self.release_hold();
        self.quit();
    }

    // ---------------------------------------------------------------------
    // Tray
    // ---------------------------------------------------------------------

    /// Enable/disable the tray at runtime (from preferences).
    pub fn set_tray_enabled(&self, enabled: bool) {
        self.update_config(|c| c.show_tray = enabled);
        #[cfg(feature = "tray")]
        {
            if enabled {
                self.start_tray();
            } else {
                self.stop_tray();
            }
        }
    }

    #[cfg(feature = "tray")]
    fn start_tray(&self) {
        if self.imp().tray.borrow().is_some() {
            return;
        }
        let (cmd_tx, cmd_rx) = async_channel::unbounded::<TrayCommand>();
        *self.imp().tray_cmd_tx.borrow_mut() = Some(cmd_tx.clone());
        let app = self.clone();
        glib::spawn_future_local(async move {
            match tray::spawn(cmd_tx).await {
                Ok(handle) => {
                    info!("tray icon registered");
                    *app.imp().tray.borrow_mut() = Some(handle);
                    app.ensure_hold();
                    app.update_tray();
                    while let Ok(cmd) = cmd_rx.recv().await {
                        match cmd {
                            TrayCommand::Open => {
                                app.present_window();
                            }
                            TrayCommand::OpenDevice(id) => {
                                let win = app.present_window();
                                if let Some(dev) = app.device_by_id(&id) {
                                    win.select_device(&dev);
                                }
                            }
                            TrayCommand::OpenMessages(id) => {
                                let win = app.present_window();
                                if let Some(dev) = app.device_by_id(&id) {
                                    win.show_messages_tab(&dev);
                                }
                            }
                            TrayCommand::SendFiles(id) => {
                                if let Some(dev) = app.device_by_id(&id) {
                                    app.pick_and_send_files(&dev);
                                }
                            }
                            TrayCommand::SendClipboard(id) => {
                                if let Some(dev) = app.device_by_id(&id) {
                                    app.clipboard().send_now(&app, &dev);
                                }
                            }
                            TrayCommand::OpenCall(id) => {
                                if let Some(dev) = app.device_by_id(&id) {
                                    app.open_in_call(&dev);
                                }
                            }
                            TrayCommand::OpenCalls(id) => {
                                if let Some(dev) = app.device_by_id(&id) {
                                    app.show_calls_tab(&dev, None);
                                }
                            }
                            TrayCommand::ShowQr => app.show_pairing_qr(),
                            TrayCommand::Quit => app.quit_app(),
                        }
                    }
                }
                Err(e) => {
                    // No StatusNotifierWatcher (e.g. GNOME without the
                    // AppIndicator extension): degrade silently.
                    info!("tray icon unavailable: {e}");
                    app.imp().tray_cmd_tx.borrow_mut().take();
                    if app.imp().background.get() || app.imp().hold_guard.borrow().is_some() {
                        // Still keep running in background when asked to.
                        app.ensure_hold();
                    }
                }
            }
        });
    }

    #[cfg(feature = "tray")]
    fn stop_tray(&self) {
        if let Some(handle) = self.imp().tray.borrow_mut().take() {
            handle.shutdown();
        }
        self.imp().tray_cmd_tx.borrow_mut().take();
        // Without a tray, a hidden window would be unreachable: drop the hold
        // unless we were explicitly started in background.
        if !self.imp().background.get() {
            self.release_hold();
        }
        if self
            .imp()
            .window
            .borrow()
            .as_ref()
            .is_none_or(|w| !w.is_visible())
            && self.imp().hold_guard.borrow().is_none()
        {
            self.quit();
        }
    }

    pub fn update_tray(&self) {
        #[cfg(feature = "tray")]
        {
            let Some(handle) = self.imp().tray.borrow().clone() else {
                return;
            };
            let store = self.devices();
            let devices: Vec<TrayDevice> = (0..store.n_items())
                .filter_map(|i| store.item(i).and_downcast::<DeviceObject>())
                .map(|d| {
                    let s = d.snapshot();
                    let caps = crate::backend::CallCaps::of(&s);
                    TrayDevice {
                        call_summary: if caps.calls {
                            crate::calls::call_summary(&s.calls, false).unwrap_or_default()
                        } else {
                            String::new()
                        },
                        in_call: caps.calls && crate::backend::calls::in_call(&s.calls),
                        missed_calls: if caps.calls { s.missed_calls } else { 0 },
                        has_calls: caps.tab(),
                        id: s.id.clone(),
                        name: s.name.clone(),
                        connected: s.connected,
                        paired: s.paired,
                        battery_level: s.battery_level,
                        battery_charging: s.battery_charging,
                        unread_messages: d.unread_messages(),
                        can_send_files: s.connected && s.has_capability("files"),
                        // Clipboard syncs automatically; the tray no longer offers a manual send.
                        can_send_clipboard: false,
                        has_messages: s.has_capability("messages"),
                    }
                })
                .collect();
            let available = self.daemon_available();
            handle.update(available, devices);
        }
    }
}

/// What to say when the phone still refuses a call because of its SIM.
fn sim_question_failure(question: DialSimError) -> String {
    match question {
        DialSimError::ChooseSim => {
            gettext("The phone asks which SIM to use for this call. Start the call on the phone.")
        }
        DialSimError::UnknownSim => gettext(
            "The phone no longer has the SIM chosen for this call. Start the call on the phone.",
        ),
    }
}
