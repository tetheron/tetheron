// SPDX-License-Identifier: GPL-3.0-or-later
//! `TetherApplication`: owns the backend, the device model, the window, the
//! tray and the background-event loop that keeps them in sync.

use std::cell::{Cell, OnceCell, RefCell};
use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib::WeakRef;
use gtk::{gio, glib};
use tracing::{info, warn};

use crate::backend::{Backend, BackendEvent, DaemonInfo, DeviceSnapshot};
use crate::config::{GtkConfig, APP_ID};
use crate::dialogs::{AddAddressDialog, AppSettingsDialog, PreferencesDialog, QrDialog};
use crate::models::DeviceObject;
#[cfg(feature = "tray")]
use crate::tray::{self, TrayCommand, TrayDevice};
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
        pub preferences: RefCell<Option<WeakRef<PreferencesDialog>>>,
        pub hold_guard: RefCell<Option<gio::ApplicationHoldGuard>>,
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
    pub fn new(mock: bool) -> Self {
        let app: Self = glib::Object::builder()
            .property("application-id", APP_ID)
            .property("flags", gio::ApplicationFlags::empty())
            .property("resource-base-path", "/org/tether/Tether")
            .build();
        app.imp().mock.set(mock);
        *app.imp().config.borrow_mut() = GtkConfig::load();

        app.add_main_option(
            "background",
            glib::Char::from(b'b'),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            "Start without showing the window (tray only)",
            None,
        );
        app.add_main_option(
            "mock",
            glib::Char::from(0u8),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            "Run against an in-process fake daemon (needs the `mock` feature)",
            None,
        );
        app.connect_handle_local_options(|app, opts| {
            if opts.contains("background") {
                app.imp().background.set(true);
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
        self.add_action_entries([
            quit,
            show,
            qr,
            add,
            prefs,
            about,
            retry,
            select,
            app_settings,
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
                self.replace_devices(devices);
                self.with_window(|w| w.set_daemon_available(true));
                self.refresh_preferences();
                self.update_tray();
            }
            BackendEvent::DaemonUnavailable => {
                imp.daemon_available.set(false);
                *imp.daemon_info.borrow_mut() = None;
                self.devices().remove_all();
                self.with_window(|w| w.set_daemon_available(false));
                self.refresh_preferences();
                self.update_tray();
            }
            BackendEvent::DaemonChanged(info) => {
                *imp.daemon_info.borrow_mut() = Some(info);
                self.refresh_preferences();
            }
            BackendEvent::DeviceAdded(snap) => {
                let id = snap.id.clone();
                let connected = snap.connected;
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
                if connected {
                    self.fetch_notifications(&dev);
                }
                self.with_window(|w| w.device_changed(&dev));
                self.update_tray();
            }
            BackendEvent::DeviceRemoved(id) => {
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
                    let was_connected = dev.connected();
                    dev.update(snap);
                    if dev.connected() && !was_connected {
                        self.fetch_notifications(&dev);
                    }
                    self.with_window(|w| w.device_changed(&dev));
                } else {
                    let dev = DeviceObject::new(snap);
                    self.devices().append(&dev);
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
                    let win = self.present_window();
                    win.focus_reply(&dev, &key);
                }
            }
            BackendEvent::PairingFinished {
                device_id,
                success,
                reason,
            } => {
                let name = self
                    .device_by_id(&device_id)
                    .map(|d| d.name())
                    .unwrap_or_else(|| "device".to_owned());
                let msg = if success {
                    format!("Paired with {name}")
                } else if reason.is_empty() {
                    format!("Pairing with {name} failed")
                } else {
                    format!("Pairing with {name} failed: {reason}")
                };
                if let Some(qr) = self.qr_dialog() {
                    qr.close();
                }
                let win = self.present_window();
                win.toast(&msg);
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
            if dev.connected() {
                self.fetch_notifications(dev);
            }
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

    pub fn show_pairing_qr(&self) {
        let win = self.present_window();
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
            .application_name("Tether")
            .application_icon(APP_ID)
            .developer_name("Tether contributors")
            .version(env!("CARGO_PKG_VERSION"))
            .license_type(gtk::License::Gpl30)
            .website("https://github.com/Manas-salian/tether")
            .issue_url("https://github.com/Manas-salian/tether/issues")
            .comments("Keep your Android phone and your Linux desktop in sync: notifications, replies and battery, over your own network.")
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
                    app.toast(&format!("Could not start the Tether service: {e}"));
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

    fn update_tray(&self) {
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
                    TrayDevice {
                        id: s.id,
                        name: s.name,
                        connected: s.connected,
                        paired: s.paired,
                        battery_level: s.battery_level,
                        battery_charging: s.battery_charging,
                    }
                })
                .collect();
            let available = self.daemon_available();
            handle.update(available, devices);
        }
    }
}
