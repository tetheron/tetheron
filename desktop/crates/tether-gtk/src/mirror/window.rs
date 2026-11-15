// SPDX-License-Identifier: GPL-3.0-or-later
//! The phone-screen window: aspect-ratio-locked video with letterboxing,
//! Back / Home / Recents and a screen-off toggle in the header bar, a menu
//! (type the clipboard, fit, stay on top, full screen, close), and the
//! input mapping of the research note (section D): left click or drag is a
//! touch, right click Back, middle click Home, the wheel scrolls, keys travel
//! as Android key codes or as committed text, Ctrl+V pastes the desktop
//! clipboard into the phone.
//!
//! The connection (`StartMirror` → fd) is read on its own thread
//! ([`MirrorConnection`]); with the cargo feature `mirror` its video goes to
//! a GStreamer pipeline whose paintable is shown here. Without the feature
//! the window says so and offers the navigation buttons only.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib::translate::ToGlibPtr;
use gtk::{gdk, gio, glib, graphene};
use tether_proto::v1::{InputAction, InputEvent, MirrorMeta};
use tracing::{debug, info, warn};

use super::framing::{ReadEnd, VideoPacket};
use super::input::{self, KeyRoute, Letterbox, PointerIds, Shortcut};
#[cfg(feature = "mirror")]
use super::pipeline::{self, FeederSlot, Pipeline, SinkKind, VideoRouter};
use super::session::{end_text, MirrorConnection, RecordHandler};
use crate::application::TetherApplication;
use crate::backend::enhance::{enhanced_status, mirror_end_text};
use crate::backend::{EnhancedCaps, EnhancedState, MirrorConfig, MirrorOptions};
use crate::calls::x11;
use crate::models::DeviceObject;

/// Least time between two pointer-move events sent to the phone.
const MOVE_INTERVAL: Duration = Duration::from_millis(8);
/// Height assumed for the header bar before the window is realised.
const HEADER_HEIGHT: i32 = 47;

/// What the reader thread tells the window.
enum ConnEvent {
    Meta(MirrorMeta),
    Ended(String),
}

/// Reader-thread side of a window's connection.
struct WindowHandler {
    tx: async_channel::Sender<ConnEvent>,
    #[cfg(feature = "mirror")]
    router: VideoRouter,
}

impl RecordHandler for WindowHandler {
    fn meta(&mut self, meta: &MirrorMeta) {
        // With video, the router tells the window and waits for its pipeline.
        #[cfg(feature = "mirror")]
        self.router.meta(meta);
        #[cfg(not(feature = "mirror"))]
        let _ = self.tx.send_blocking(ConnEvent::Meta(*meta));
    }

    fn video(&mut self, packet: VideoPacket) {
        #[cfg(feature = "mirror")]
        self.router.video(packet);
        #[cfg(not(feature = "mirror"))]
        drop(packet);
    }

    fn ended(&mut self, end: ReadEnd) {
        let _ = self.tx.send_blocking(ConnEvent::Ended(end_text(&end)));
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MirrorWindow {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub title: adw::WindowTitle,
        pub toasts: adw::ToastOverlay,
        pub banner: adw::Banner,
        pub stack: gtk::Stack,
        pub picture: gtk::Picture,
        pub busy_label: gtk::Label,
        pub ended_page: adw::StatusPage,
        pub reconnect: gtk::Button,
        pub setup: gtk::Button,
        pub nav: gtk::Box,
        pub screen_off: gtk::ToggleButton,
        pub keep_above: OnceCell<gio::SimpleAction>,
        pub im: OnceCell<gtk::IMMulticontext>,

        /// Start the next session with the phone's screen off.
        pub want_screen_off: Cell<bool>,
        /// Bumped by every (re)start and by closing; stale async results and
        /// reader events compare against it.
        pub session: Cell<u32>,
        pub connection: RefCell<Option<MirrorConnection>>,
        pub mirror_id: RefCell<Option<String>>,
        /// Size from the current `MirrorMeta`; `(0, 0)` before the first.
        pub frame: Cell<(u32, u32)>,
        pub closing: Cell<bool>,
        /// Programmatic toggle updates must not send commands.
        pub updating: Cell<bool>,

        #[cfg(feature = "mirror")]
        pub slot: OnceCell<std::sync::Arc<FeederSlot>>,
        #[cfg(feature = "mirror")]
        pub pipeline: RefCell<Option<Pipeline>>,
        #[cfg(feature = "mirror")]
        pub bus_watch: RefCell<Option<gst::bus::BusWatchGuard>>,
        /// Decoders that failed in this window; skipped from then on.
        #[cfg(feature = "mirror")]
        pub failed_decoders: RefCell<Vec<String>>,

        // --- input state ---
        /// Hardware key code → Android key code of keys that are down.
        pub keys_down: RefCell<HashMap<u32, u32>>,
        /// The mouse "finger" is down (pointer id 0).
        pub mouse_down: Cell<bool>,
        pub drag_start: Cell<(f64, f64)>,
        pub pointer: Cell<(f64, f64)>,
        pub last_move: Cell<Option<Instant>>,
        pub touches: RefCell<PointerIds>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MirrorWindow {
        const NAME: &'static str = "TetherMirrorWindow";
        type Type = super::MirrorWindow;
        type ParentType = adw::Window;
    }

    impl ObjectImpl for MirrorWindow {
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
    impl WidgetImpl for MirrorWindow {}
    impl WindowImpl for MirrorWindow {
        fn close_request(&self) -> glib::Propagation {
            self.obj().shut_down();
            self.parent_close_request()
        }
    }
    impl AdwWindowImpl for MirrorWindow {}
}

glib::wrapper! {
    pub struct MirrorWindow(ObjectSubclass<imp::MirrorWindow>)
        @extends adw::Window, gtk::Window, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native,
                    gtk::Root, gtk::ShortcutManager;
}

impl MirrorWindow {
    pub fn new(app: &TetherApplication, device: &DeviceObject, screen_off: bool) -> Self {
        let win: Self = glib::Object::builder()
            .property("application", app)
            .property("title", "Phone screen")
            .property("default-width", 360)
            .property("default-height", 720)
            .build();
        win.set_size_request(240, 240);
        let imp = win.imp();
        imp.device.set(device.clone()).expect("fresh window");
        imp.want_screen_off.set(screen_off);
        imp.title.set_title(&device.name());

        let weak = win.downgrade();
        let id = device.connect_enhanced_changed(move |_| {
            if let Some(w) = weak.upgrade() {
                w.device_changed();
            }
        });
        imp.handlers.borrow_mut().push(id);
        let weak = win.downgrade();
        let id = device.connect_notify_local(Some("name"), move |dev, _| {
            if let Some(w) = weak.upgrade() {
                w.imp().title.set_title(&dev.name());
            }
        });
        imp.handlers.borrow_mut().push(id);
        win.device_changed();
        win
    }

    pub fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    /// The id of the running mirror, if any.
    pub fn mirror_id(&self) -> Option<String> {
        self.imp().mirror_id.borrow().clone()
    }

    // ---------------------------------------------------------------------
    // UI
    // ---------------------------------------------------------------------

    fn build_ui(&self) {
        let imp = self.imp();
        self.add_css_class("mirror-window");

        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&imp.title));

        imp.nav.set_orientation(gtk::Orientation::Horizontal);
        imp.nav.add_css_class("linked");
        for (icon, tooltip, keycode) in [
            (
                "go-previous-symbolic",
                "Back (right click, Alt+B)",
                input::KEYCODE_BACK,
            ),
            (
                "go-home-symbolic",
                "Home (middle click, Alt+H)",
                input::KEYCODE_HOME,
            ),
            (
                "view-grid-symbolic",
                "Recent apps (Alt+S)",
                input::KEYCODE_APP_SWITCH,
            ),
        ] {
            let b = gtk::Button::from_icon_name(icon);
            b.set_tooltip_text(Some(tooltip));
            b.set_focus_on_click(false);
            let win = self.clone();
            b.connect_clicked(move |_| {
                win.click_key(keycode);
                win.imp().picture.grab_focus();
            });
            imp.nav.append(&b);
        }
        header.pack_start(&imp.nav);

        let menu = gio::Menu::new();
        let section = gio::Menu::new();
        section.append(
            Some("Type the clipboard as text"),
            Some("mirror.type-clipboard"),
        );
        section.append(Some("Paste the clipboard"), Some("mirror.paste"));
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some("Fit the window to the screen"), Some("mirror.fit"));
        section.append(Some("Full screen"), Some("mirror.fullscreen"));
        section.append(Some("Stay on top"), Some("mirror.keep-above"));
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some("Close"), Some("window.close"));
        menu.append_section(None, &section);
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text("Menu")
            .menu_model(&menu)
            .build();
        header.pack_end(&menu_button);

        imp.screen_off.set_icon_name("display-brightness-symbolic");
        imp.screen_off.set_tooltip_text(Some(
            "Turn the phone's own screen off while it is shown here (Alt+O)",
        ));
        imp.screen_off.set_focus_on_click(false);
        let win = self.clone();
        imp.screen_off.connect_toggled(move |b| {
            if !win.imp().updating.get() {
                win.set_screen_off(b.is_active());
            }
        });
        header.pack_end(&imp.screen_off);

        // Connecting page.
        let busy = gtk::Box::new(gtk::Orientation::Vertical, 12);
        busy.set_valign(gtk::Align::Center);
        busy.set_halign(gtk::Align::Center);
        let spinner = gtk::Spinner::new();
        spinner.set_size_request(32, 32);
        spinner.set_spinning(true);
        busy.append(&spinner);
        imp.busy_label.set_text("Opening the phone screen…");
        imp.busy_label.add_css_class("dim-label");
        imp.busy_label.set_wrap(true);
        imp.busy_label.set_justify(gtk::Justification::Center);
        busy.append(&imp.busy_label);
        imp.stack.add_named(&busy, Some("busy"));

        // Video page.
        imp.picture.set_content_fit(gtk::ContentFit::Contain);
        imp.picture.set_can_shrink(true);
        imp.picture.set_focusable(true);
        imp.picture.set_hexpand(true);
        imp.picture.set_vexpand(true);
        imp.picture.add_css_class("mirror-video");
        #[cfg(feature = "mirror")]
        imp.stack.add_named(&imp.picture, Some("video"));
        #[cfg(not(feature = "mirror"))]
        {
            let page = adw::StatusPage::builder()
                .icon_name("video-display-symbolic")
                .title("No video in this build")
                .description(
                    "This copy of Tether was built without mirroring, so it cannot show the \
                     phone's screen. The buttons above still work. Install the regular Tether \
                     package to see the screen.",
                )
                .build();
            imp.stack.add_named(&page, Some("video"));
        }

        // Ended / error page.
        imp.ended_page
            .set_icon_name(Some("network-offline-symbolic"));
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        buttons.set_halign(gtk::Align::Center);
        imp.reconnect.set_label("Reconnect");
        imp.reconnect.add_css_class("pill");
        imp.reconnect.add_css_class("suggested-action");
        let win = self.clone();
        imp.reconnect.connect_clicked(move |_| win.start());
        buttons.append(&imp.reconnect);
        imp.setup.set_label("Open set-up");
        imp.setup.add_css_class("pill");
        imp.setup.set_visible(false);
        let win = self.clone();
        imp.setup.connect_clicked(move |_| {
            let app = TetherApplication::default();
            app.show_enhanced_setup(&win.device());
        });
        buttons.append(&imp.setup);
        imp.ended_page.set_child(Some(&buttons));
        imp.stack.add_named(&imp.ended_page, Some("ended"));

        imp.stack
            .set_transition_type(gtk::StackTransitionType::Crossfade);
        imp.stack.set_vexpand(true);
        imp.banner.set_revealed(false);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&imp.banner);
        content.append(&imp.stack);
        imp.toasts.set_child(Some(&content));

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&imp.toasts));
        self.set_content(Some(&view));

        self.setup_actions();
        self.setup_input();
    }

    fn setup_actions(&self) {
        let group = gio::SimpleActionGroup::new();
        let add = |name: &str, f: fn(&Self)| {
            let action = gio::SimpleAction::new(name, None);
            let weak = self.downgrade();
            action.connect_activate(move |_, _| {
                if let Some(w) = weak.upgrade() {
                    f(&w);
                }
            });
            group.add_action(&action);
        };
        add("type-clipboard", |w| w.send_clipboard(false));
        add("paste", |w| w.send_clipboard(true));
        add("fit", Self::fit_window);
        add("fullscreen", Self::toggle_fullscreen);

        let keep_above = gio::SimpleAction::new_stateful("keep-above", None, &false.to_variant());
        let weak = self.downgrade();
        keep_above.connect_activate(move |action, _| {
            let Some(w) = weak.upgrade() else { return };
            let on = !action
                .state()
                .and_then(|s| s.get::<bool>())
                .unwrap_or(false);
            action.set_state(&on.to_variant());
            x11::set_keep_above(w.upcast_ref(), on);
        });
        // The toolkit cannot do this on Wayland; offered on X11 only.
        keep_above.set_enabled(false);
        let weak = self.downgrade();
        self.connect_realize(move |_| {
            if let Some(w) = weak.upgrade() {
                if let Some(a) = w.imp().keep_above.get() {
                    a.set_enabled(x11::is_x11(w.upcast_ref()));
                }
            }
        });
        group.add_action(&keep_above);
        let _ = self.imp().keep_above.set(keep_above);
        self.insert_action_group("mirror", Some(&group));
    }

    fn toast(&self, text: &str) {
        self.imp().toasts.add_toast(adw::Toast::new(text));
    }

    fn show_busy(&self, text: &str) {
        let imp = self.imp();
        imp.busy_label.set_text(text);
        imp.stack.set_visible_child_name("busy");
    }

    fn show_ended(&self, title: &str, text: &str) {
        let imp = self.imp();
        let d = self.device().snapshot();
        let ready = d.enhanced_state == EnhancedState::Ready;
        imp.ended_page.set_title(title);
        imp.ended_page
            .set_description(Some(&glib::markup_escape_text(text)));
        imp.reconnect.set_sensitive(ready);
        imp.setup.set_visible(matches!(
            d.enhanced_state,
            EnhancedState::NotSetUp | EnhancedState::Unavailable | EnhancedState::Unauthorized
        ));
        imp.stack.set_visible_child_name("ended");
        imp.title.set_subtitle("");
        self.update_controls();
    }

    /// Header buttons follow what the helper can do and whether a mirror runs.
    fn update_controls(&self) {
        let imp = self.imp();
        let caps = EnhancedCaps::of(&self.device().snapshot());
        let running = imp.connection.borrow().is_some();
        imp.nav.set_sensitive(running && caps.input);
        imp.screen_off.set_visible(caps.screen_off);
        imp.screen_off.set_sensitive(running);
    }

    fn device_changed(&self) {
        let imp = self.imp();
        let d = self.device().snapshot();
        // The screen-off state may be changed from elsewhere (`tether-cli`).
        if let Some(id) = imp.mirror_id.borrow().as_ref() {
            if let Some(m) = d.mirrors.iter().find(|m| &m.id == id) {
                imp.updating.set(true);
                imp.screen_off.set_active(m.screen_off);
                imp.updating.set(false);
            }
        }
        if imp.stack.visible_child_name().as_deref() == Some("ended") {
            imp.reconnect
                .set_sensitive(d.enhanced_state == EnhancedState::Ready);
        }
        self.update_controls();
    }

    // ---------------------------------------------------------------------
    // Session
    // ---------------------------------------------------------------------

    /// `StartMirror()` and attach to the connection. Also the reconnect path.
    pub fn start(&self) {
        let imp = self.imp();
        self.stop_session();
        let session = imp.session.get();
        imp.closing.set(false);
        imp.banner.set_revealed(false);
        self.show_busy("Opening the phone screen…");

        let app = TetherApplication::default();
        let d = self.device().snapshot();
        if d.enhanced_state != EnhancedState::Ready {
            let info = app.daemon_info().unwrap_or_default();
            let status = enhanced_status(&d, info.adb_state, &info.adb_version);
            self.show_ended(status.title, &status.description);
            return;
        }
        let cfg = app.config();
        let options = MirrorOptions {
            screen_off: imp.want_screen_off.get(),
            stay_awake: Some(true),
            max_size: (cfg.mirror_max_size > 0).then_some(cfg.mirror_max_size),
            bitrate: (cfg.mirror_bitrate > 0).then_some(cfg.mirror_bitrate),
            codec: Some("h264".into()),
            ..Default::default()
        };
        #[cfg(feature = "mirror")]
        self.check_video_support();

        let backend = app.backend();
        let win = self.clone();
        let device_id = d.id.clone();
        glib::spawn_future_local(async move {
            let result = backend.start_mirror(&device_id, &options).await;
            let imp = win.imp();
            if imp.session.get() != session || imp.closing.get() {
                // Superseded while waiting: give the mirror back.
                if let Ok((id, _fd)) = result {
                    let _ = backend.stop_mirror(&device_id, &id).await;
                }
                return;
            }
            let (mirror_id, fd) = match result {
                Ok(ok) => ok,
                Err(e) => {
                    warn!(device = %device_id, "StartMirror failed: {e}");
                    win.show_ended("Could not open the phone screen", &e.to_string());
                    return;
                }
            };
            info!(device = %device_id, mirror = %mirror_id, "mirror started");
            let (tx, rx) = async_channel::unbounded::<ConnEvent>();
            let handler = WindowHandler {
                #[cfg(feature = "mirror")]
                router: {
                    let tx = tx.clone();
                    VideoRouter::new(win.slot(), move |meta| {
                        let _ = tx.send_blocking(ConnEvent::Meta(*meta));
                    })
                },
                tx,
            };
            match MirrorConnection::open(fd, handler) {
                Ok(conn) => {
                    *imp.connection.borrow_mut() = Some(conn);
                    *imp.mirror_id.borrow_mut() = Some(mirror_id);
                    imp.updating.set(true);
                    imp.screen_off.set_active(options.screen_off);
                    imp.updating.set(false);
                    win.update_controls();
                    win.show_busy("Waiting for the first picture…");
                }
                Err(e) => {
                    let _ = backend.stop_mirror(&device_id, &mirror_id).await;
                    win.show_ended("Could not open the phone screen", &e.to_string());
                    return;
                }
            }
            while let Ok(event) = rx.recv().await {
                if win.imp().session.get() != session {
                    break;
                }
                match event {
                    ConnEvent::Meta(meta) => win.on_meta(&meta),
                    ConnEvent::Ended(text) => {
                        win.on_ended(&text);
                        break;
                    }
                }
            }
        });
    }

    /// Drop the connection and the pipeline of the current session.
    fn stop_session(&self) {
        let imp = self.imp();
        imp.session.set(imp.session.get().wrapping_add(1));
        self.release_all_input();
        let conn = imp.connection.borrow_mut().take();
        let mirror_id = imp.mirror_id.borrow_mut().take();
        #[cfg(feature = "mirror")]
        self.drop_pipeline();
        imp.frame.set((0, 0));
        if let Some(mut conn) = conn {
            conn.close();
        }
        if let Some(id) = mirror_id {
            // Closing the connection is enough; this frees the id at once.
            let backend = TetherApplication::default().backend();
            let device_id = self.device().id();
            glib::spawn_future_local(async move {
                if let Err(e) = backend.stop_mirror(&device_id, &id).await {
                    debug!(mirror = %id, "StopMirror: {e}");
                }
            });
        }
    }

    /// The window is closing.
    fn shut_down(&self) {
        self.imp().closing.set(true);
        self.stop_session();
    }

    /// A new stream (start, rotation, resize).
    fn on_meta(&self, meta: &MirrorMeta) {
        let imp = self.imp();
        let previous = imp.frame.get();
        imp.frame.set((meta.width, meta.height));
        info!(
            width = meta.width,
            height = meta.height,
            rotation = meta.rotation,
            "mirror stream"
        );
        // Touches that are down refer to the old frame.
        self.release_all_input();
        // With video, the placeholder stays until the first decoded frame.
        #[cfg(feature = "mirror")]
        self.build_pipeline();
        #[cfg(not(feature = "mirror"))]
        imp.stack.set_visible_child_name("video");
        if previous != (meta.width, meta.height) && !self.is_fullscreen() && !self.is_maximized() {
            // After this cycle, so a window that is just being mapped has
            // its real chrome height and takes the new size.
            let weak = self.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(w) = weak.upgrade() {
                    w.fit_window();
                }
            });
        }
        imp.picture.grab_focus();
        self.update_controls();
    }

    /// The connection closed under us.
    fn on_ended(&self, text: &str) {
        let imp = self.imp();
        if imp.closing.get() || imp.connection.borrow().is_none() {
            return;
        }
        self.stop_session();
        self.show_ended("The phone screen stopped", text);
    }

    /// `MirrorEnded(id, reason)` from the daemon.
    pub fn mirror_ended(&self, mirror_id: &str, reason: &str) {
        if self.imp().mirror_id.borrow().as_deref() != Some(mirror_id) {
            return;
        }
        self.on_ended(&mirror_end_text(reason));
    }

    fn set_screen_off(&self, off: bool) {
        let imp = self.imp();
        imp.want_screen_off.set(off);
        let Some(mirror_id) = imp.mirror_id.borrow().clone() else {
            return;
        };
        let backend = TetherApplication::default().backend();
        let device_id = self.device().id();
        let win = self.clone();
        glib::spawn_future_local(async move {
            let config = MirrorConfig {
                screen_off: Some(off),
                ..Default::default()
            };
            if let Err(e) = backend
                .configure_mirror(&device_id, &mirror_id, config)
                .await
            {
                win.toast(&format!("Could not switch the phone's screen: {e}"));
                let imp = win.imp();
                imp.updating.set(true);
                imp.screen_off.set_active(!off);
                imp.updating.set(false);
                imp.want_screen_off.set(!off);
            }
        });
    }

    // ---------------------------------------------------------------------
    // Video (feature `mirror`)
    // ---------------------------------------------------------------------

    #[cfg(feature = "mirror")]
    fn slot(&self) -> std::sync::Arc<FeederSlot> {
        self.imp().slot.get_or_init(FeederSlot::new).clone()
    }

    /// Tell the user up front when GStreamer or a plugin is missing.
    #[cfg(feature = "mirror")]
    fn check_video_support(&self) {
        let problem = match pipeline::init() {
            Err(e) => Some(e),
            Ok(()) => pipeline::missing_plugins(),
        };
        if let Some(text) = problem {
            warn!("mirror video unavailable: {text}");
            self.imp().banner.set_title(&text);
            self.imp().banner.set_revealed(true);
        }
    }

    #[cfg(feature = "mirror")]
    fn drop_pipeline(&self) {
        let imp = self.imp();
        self.slot().clear();
        imp.bus_watch.borrow_mut().take();
        imp.picture.set_paintable(gdk::Paintable::NONE);
        imp.pipeline.borrow_mut().take();
    }

    /// Build a pipeline for the stream that just started and hand it to the
    /// reader thread, which is waiting for it.
    #[cfg(feature = "mirror")]
    fn build_pipeline(&self) {
        let imp = self.imp();
        imp.bus_watch.borrow_mut().take();
        imp.pipeline.borrow_mut().take();
        let software = TetherApplication::default()
            .config()
            .mirror_software_decoding;
        let built = pipeline::init().and_then(|()| {
            let candidates = pipeline::available_decoders(software);
            Pipeline::build_first(&candidates, &imp.failed_decoders.borrow(), || SinkKind::Gtk)
        });
        match built {
            Ok(p) => {
                let paintable = p.paintable();
                imp.picture.set_paintable(paintable.as_ref());
                // Show the picture once the first frame is there.
                if let Some(paintable) = paintable {
                    let weak = self.downgrade();
                    let session = imp.session.get();
                    paintable.connect_invalidate_contents(move |_| {
                        if let Some(w) = weak.upgrade() {
                            let imp = w.imp();
                            if imp.session.get() == session
                                && imp.stack.visible_child_name().as_deref() == Some("busy")
                            {
                                imp.stack.set_visible_child_name("video");
                                imp.picture.grab_focus();
                            }
                        }
                    });
                }
                imp.title
                    .set_subtitle(&format!("{} × {}", imp.frame.get().0, imp.frame.get().1));
                let weak = self.downgrade();
                let decoder = p.decoder().to_owned();
                let watch = p.bus().add_watch_local(move |_, msg| {
                    if let Some(err) = pipeline::bus_error(msg) {
                        if let Some(w) = weak.upgrade() {
                            // Not from inside the watch: rebuilding drops it.
                            let decoder = decoder.clone();
                            glib::idle_add_local_once(move || w.on_decoder_error(&decoder, &err));
                        }
                    }
                    glib::ControlFlow::Continue
                });
                match watch {
                    Ok(guard) => *imp.bus_watch.borrow_mut() = Some(guard),
                    Err(e) => warn!("cannot watch the video pipeline: {e}"),
                }
                self.slot().set(p.appsrc());
                *imp.pipeline.borrow_mut() = Some(p);
                if imp.banner.is_revealed() && pipeline::missing_plugins().is_none() {
                    imp.banner.set_revealed(false);
                }
            }
            Err(e) => {
                warn!("no usable video decoder: {e}");
                // Let the reader carry on without video; input still works.
                self.slot().clear();
                imp.picture.set_paintable(gdk::Paintable::NONE);
                imp.banner
                    .set_title(&format!("The video cannot be shown: {e}"));
                imp.banner.set_revealed(true);
                imp.stack.set_visible_child_name("video");
            }
        }
    }

    /// A decoder failed while running: fall back to the next one and ask the
    /// phone for a key frame.
    #[cfg(feature = "mirror")]
    fn on_decoder_error(&self, decoder: &str, error: &str) {
        let imp = self.imp();
        let current = imp
            .pipeline
            .borrow()
            .as_ref()
            .map(|p| p.decoder().to_owned());
        if current.as_deref() != Some(decoder) || imp.connection.borrow().is_none() {
            return; // an old pipeline's last words
        }
        warn!(decoder, "video decoder failed: {error}");
        imp.failed_decoders.borrow_mut().push(decoder.to_owned());
        self.build_pipeline();
        let Some(mirror_id) = imp.mirror_id.borrow().clone() else {
            return;
        };
        let backend = TetherApplication::default().backend();
        let device_id = self.device().id();
        glib::spawn_future_local(async move {
            let config = MirrorConfig {
                request_keyframe: true,
                ..Default::default()
            };
            if let Err(e) = backend
                .configure_mirror(&device_id, &mirror_id, config)
                .await
            {
                debug!("key frame request failed: {e}");
            }
        });
    }

    // ---------------------------------------------------------------------
    // Window size
    // ---------------------------------------------------------------------

    /// Resize the window so the video fills it without bars.
    fn fit_window(&self) {
        let imp = self.imp();
        let (fw, fh) = imp.frame.get();
        if fw == 0 || fh == 0 {
            return;
        }
        if self.is_fullscreen() {
            self.unfullscreen();
        }
        if self.is_maximized() {
            self.unmaximize();
        }
        let display = gtk::prelude::WidgetExt::display(self);
        let monitor = self
            .surface()
            .and_then(|s| display.monitor_at_surface(&s))
            .or_else(|| display.monitors().item(0).and_downcast::<gdk::Monitor>());
        let (mw, mh) = monitor
            .map(|m| (m.geometry().width(), m.geometry().height()))
            .unwrap_or((1280, 800));
        // The header bar and the banner sit above the video.
        let chrome = if imp.stack.height() > 0 && self.height() > imp.stack.height() {
            self.height() - imp.stack.height()
        } else {
            HEADER_HEIGHT
        };
        // Leave room for panels and the window frame.
        let max_w = (f64::from(mw) * 0.9) as i32;
        let max_h = (f64::from(mh) * 0.85) as i32 - chrome;
        let (w, h) = input::fit_size(fw, fh, max_w, max_h);
        self.set_default_size(w.max(240), h + chrome);
    }

    fn toggle_fullscreen(&self) {
        if self.is_fullscreen() {
            self.unfullscreen();
        } else {
            self.fullscreen();
        }
    }

    // ---------------------------------------------------------------------
    // Input
    // ---------------------------------------------------------------------

    fn can_input(&self) -> bool {
        let imp = self.imp();
        imp.connection.borrow().is_some()
            && imp.frame.get().0 > 0
            && EnhancedCaps::of(&self.device().snapshot()).input
    }

    fn send(&self, event: &InputEvent) {
        if let Some(conn) = self.imp().connection.borrow().as_ref() {
            conn.send(event);
        }
    }

    /// Key down and up.
    fn click_key(&self, keycode: u32) {
        self.send(&input::key_event(InputAction::Down, keycode, 0, 0));
        self.send(&input::key_event(InputAction::Up, keycode, 0, 0));
    }

    fn letterbox(&self) -> Option<Letterbox> {
        let imp = self.imp();
        let (fw, fh) = imp.frame.get();
        Letterbox::new(
            f64::from(imp.picture.width()),
            f64::from(imp.picture.height()),
            fw,
            fh,
        )
    }

    /// Release everything that is down (focus loss, rotation, end): no stuck
    /// keys or fingers on the phone.
    fn release_all_input(&self) {
        let imp = self.imp();
        let keys: Vec<u32> = imp.keys_down.borrow_mut().drain().map(|(_, k)| k).collect();
        for keycode in keys {
            self.send(&input::key_event(InputAction::Up, keycode, 0, 0));
        }
        let frame = imp.frame.get();
        if imp.mouse_down.replace(false) {
            self.send(&input::touch_event(
                InputAction::Cancel,
                0,
                (0.0, 0.0),
                frame,
            ));
        }
        let touches = imp.touches.borrow_mut().clear();
        for id in touches {
            self.send(&input::touch_event(
                InputAction::Cancel,
                id,
                (0.0, 0.0),
                frame,
            ));
        }
    }

    /// Ctrl+V / menu: put the desktop clipboard into the phone, either as a
    /// paste (`InputPaste`) or typed as text (`InputText`).
    fn send_clipboard(&self, paste: bool) {
        if !self.can_input() {
            return;
        }
        let clipboard = gtk::prelude::WidgetExt::display(self).clipboard();
        let win = self.clone();
        glib::spawn_future_local(async move {
            match clipboard.read_text_future().await {
                Ok(Some(text)) if !text.is_empty() => {
                    if paste {
                        win.send(&input::paste_event(&text));
                    } else {
                        win.send(&input::text_event(&text));
                    }
                }
                Ok(_) => win.toast("The clipboard has no text"),
                Err(e) => {
                    debug!("clipboard read failed: {e}");
                    win.toast("The clipboard has no text");
                }
            }
        });
    }

    fn run_shortcut(&self, shortcut: Shortcut) {
        match shortcut {
            Shortcut::Paste => self.send_clipboard(true),
            Shortcut::TypeClipboard => self.send_clipboard(false),
            Shortcut::Fullscreen => self.toggle_fullscreen(),
            Shortcut::Key(keycode) => self.click_key(keycode),
            Shortcut::ToggleScreenOff => {
                let b = &self.imp().screen_off;
                if b.is_visible() && b.is_sensitive() {
                    b.set_active(!b.is_active());
                }
            }
            Shortcut::FitWindow => self.fit_window(),
        }
    }

    fn setup_input(&self) {
        let imp = self.imp();
        let picture = &imp.picture;

        // --- keyboard -----------------------------------------------------
        let im = gtk::IMMulticontext::new();
        im.set_client_widget(Some(picture));
        let weak = self.downgrade();
        im.connect_commit(move |_, text| {
            if let Some(w) = weak.upgrade() {
                if w.can_input() && !text.is_empty() {
                    w.send(&input::text_event(text));
                }
            }
        });
        let _ = imp.im.set(im);

        let keys = gtk::EventControllerKey::new();
        let weak = self.downgrade();
        keys.connect_key_pressed(move |ctrl, keyval, hw_code, state| match weak.upgrade() {
            Some(w) => w.key_pressed(ctrl, keyval, hw_code, state),
            None => glib::Propagation::Proceed,
        });
        let weak = self.downgrade();
        keys.connect_key_released(move |ctrl, keyval, hw_code, state| {
            if let Some(w) = weak.upgrade() {
                w.key_released(ctrl, keyval, hw_code, state);
            }
        });
        picture.add_controller(keys);

        let focus = gtk::EventControllerFocus::new();
        let weak = self.downgrade();
        focus.connect_enter(move |_| {
            if let Some(im) = weak.upgrade().and_then(|w| w.imp().im.get().cloned()) {
                im.focus_in();
            }
        });
        let weak = self.downgrade();
        focus.connect_leave(move |_| {
            if let Some(w) = weak.upgrade() {
                if let Some(im) = w.imp().im.get() {
                    im.focus_out();
                    im.reset();
                }
                w.release_all_input();
            }
        });
        picture.add_controller(focus);

        // --- mouse: left button is a finger --------------------------------
        let drag = gtk::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        let weak = self.downgrade();
        drag.connect_drag_begin(move |gesture, x, y| {
            let Some(w) = weak.upgrade() else { return };
            w.imp().picture.grab_focus();
            if is_touchscreen(gesture) || !w.can_input() {
                return;
            }
            let Some(pos) = w.letterbox().and_then(|lb| lb.map(x, y)) else {
                return; // started in the bars
            };
            let imp = w.imp();
            imp.mouse_down.set(true);
            imp.drag_start.set((x, y));
            imp.last_move.set(None);
            w.send(&input::touch_event(
                InputAction::Down,
                0,
                pos,
                imp.frame.get(),
            ));
        });
        let weak = self.downgrade();
        drag.connect_drag_update(move |_, dx, dy| {
            let Some(w) = weak.upgrade() else { return };
            let imp = w.imp();
            if !imp.mouse_down.get() {
                return;
            }
            let now = Instant::now();
            if imp
                .last_move
                .get()
                .is_some_and(|t| now.duration_since(t) < MOVE_INTERVAL)
            {
                return;
            }
            imp.last_move.set(Some(now));
            let (sx, sy) = imp.drag_start.get();
            if let Some(lb) = w.letterbox() {
                let pos = lb.map_clamped(sx + dx, sy + dy);
                w.send(&input::touch_event(
                    InputAction::Move,
                    0,
                    pos,
                    imp.frame.get(),
                ));
            }
        });
        let weak = self.downgrade();
        drag.connect_drag_end(move |_, dx, dy| {
            let Some(w) = weak.upgrade() else { return };
            let imp = w.imp();
            if !imp.mouse_down.replace(false) {
                return;
            }
            let (sx, sy) = imp.drag_start.get();
            let pos = w
                .letterbox()
                .map(|lb| lb.map_clamped(sx + dx, sy + dy))
                .unwrap_or((0.0, 0.0));
            w.send(&input::touch_event(
                InputAction::Up,
                0,
                pos,
                imp.frame.get(),
            ));
        });
        picture.add_controller(drag);

        // --- mouse: other buttons are navigation keys -----------------------
        let click = gtk::GestureClick::new();
        click.set_button(0);
        let weak = self.downgrade();
        click.connect_pressed(move |gesture, _, _, _| {
            let Some(w) = weak.upgrade() else { return };
            if is_touchscreen(gesture) || !w.can_input() {
                return;
            }
            if let Some(keycode) = input::button_keycode(gesture.current_button()) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                w.click_key(keycode);
            }
        });
        picture.add_controller(click);

        // --- pointer position for the wheel ---------------------------------
        let motion = gtk::EventControllerMotion::new();
        let weak = self.downgrade();
        motion.connect_motion(move |_, x, y| {
            if let Some(w) = weak.upgrade() {
                w.imp().pointer.set((x, y));
            }
        });
        picture.add_controller(motion);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = self.downgrade();
        scroll.connect_scroll(move |ctrl, dx, dy| {
            let Some(w) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !w.can_input() {
                return glib::Propagation::Proceed;
            }
            let (x, y) = w.imp().pointer.get();
            let Some(pos) = w.letterbox().and_then(|lb| lb.map(x, y)) else {
                return glib::Propagation::Proceed;
            };
            let pixels = ctrl.unit() == gdk::ScrollUnit::Surface;
            let (h, v) = input::scroll_amount(dx, dy, pixels);
            if h != 0.0 || v != 0.0 {
                w.send(&input::scroll_event(pos, w.imp().frame.get(), h, v));
            }
            glib::Propagation::Stop
        });
        picture.add_controller(scroll);

        // --- touchscreen: every finger is a pointer --------------------------
        let legacy = gtk::EventControllerLegacy::new();
        let weak = self.downgrade();
        legacy.connect_event(move |_, event| match weak.upgrade() {
            Some(w) if w.touch_event(event) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        picture.add_controller(legacy);
    }

    fn key_pressed(
        &self,
        ctrl: &gtk::EventControllerKey,
        keyval: gdk::Key,
        hw_code: u32,
        state: gdk::ModifierType,
    ) -> glib::Propagation {
        if let Some(shortcut) = input::shortcut(keyval, state) {
            self.run_shortcut(shortcut);
            return glib::Propagation::Stop;
        }
        if !self.can_input() {
            return glib::Propagation::Proceed;
        }
        let imp = self.imp();
        // Characters go through the input method (dead keys, compose, IBus)
        // and arrive as committed text.
        if input::wants_input_method(keyval, state) {
            if let (Some(im), Some(event)) = (imp.im.get(), ctrl.current_event()) {
                if im.filter_keypress(&event) {
                    return glib::Propagation::Stop;
                }
            }
        }
        match input::route_key(keyval) {
            KeyRoute::Key(keycode) => {
                let repeat = u32::from(imp.keys_down.borrow().contains_key(&hw_code));
                imp.keys_down.borrow_mut().insert(hw_code, keycode);
                self.send(&input::key_event(
                    InputAction::Down,
                    keycode,
                    input::meta_state(state),
                    repeat,
                ));
                glib::Propagation::Stop
            }
            KeyRoute::Ignore => glib::Propagation::Proceed,
        }
    }

    fn key_released(
        &self,
        ctrl: &gtk::EventControllerKey,
        keyval: gdk::Key,
        hw_code: u32,
        state: gdk::ModifierType,
    ) {
        let imp = self.imp();
        if input::wants_input_method(keyval, state) {
            if let (Some(im), Some(event)) = (imp.im.get(), ctrl.current_event()) {
                im.filter_keypress(&event);
            }
        }
        let keycode = imp.keys_down.borrow_mut().remove(&hw_code);
        if let Some(keycode) = keycode {
            self.send(&input::key_event(
                InputAction::Up,
                keycode,
                input::meta_state(state),
                0,
            ));
        }
    }

    /// Raw touchscreen events. Returns true when the event was a touch.
    fn touch_event(&self, event: &gdk::Event) -> bool {
        let action = match event.event_type() {
            gdk::EventType::TouchBegin => InputAction::Down,
            gdk::EventType::TouchUpdate => InputAction::Move,
            gdk::EventType::TouchEnd => InputAction::Up,
            gdk::EventType::TouchCancel => InputAction::Cancel,
            _ => return false,
        };
        if !self.can_input() {
            return true;
        }
        let imp = self.imp();
        let sequence = {
            let seq = event.event_sequence();
            let ptr: *const gdk::ffi::GdkEventSequence = seq.to_glib_none().0;
            ptr as usize
        };
        // Surface coordinates → picture coordinates.
        let pos = event.position().and_then(|(x, y)| {
            let native = imp.picture.native()?;
            let (nx, ny) = native.surface_transform();
            let p = native.compute_point(
                &imp.picture,
                &graphene::Point::new((x - nx) as f32, (y - ny) as f32),
            )?;
            Some((f64::from(p.x()), f64::from(p.y())))
        });
        let Some(lb) = self.letterbox() else {
            return true;
        };
        let frame = imp.frame.get();
        match action {
            InputAction::Down => {
                imp.picture.grab_focus();
                let Some(frame_pos) = pos.and_then(|(x, y)| lb.map(x, y)) else {
                    return true;
                };
                let id = imp.touches.borrow_mut().get_or_assign(sequence);
                if let Some(id) = id {
                    self.send(&input::touch_event(action, id, frame_pos, frame));
                }
            }
            InputAction::Move => {
                let id = imp.touches.borrow().get(sequence);
                if let (Some(id), Some((x, y))) = (id, pos) {
                    self.send(&input::touch_event(action, id, lb.map_clamped(x, y), frame));
                }
            }
            _ => {
                let id = imp.touches.borrow_mut().release(sequence);
                if let Some(id) = id {
                    let frame_pos = pos.map(|(x, y)| lb.map_clamped(x, y)).unwrap_or((0.0, 0.0));
                    self.send(&input::touch_event(action, id, frame_pos, frame));
                }
            }
        }
        true
    }
}

/// Is the event a gesture is handling from a touchscreen? Those are handled
/// as real multi-touch by the legacy controller.
fn is_touchscreen(gesture: &impl IsA<gtk::EventController>) -> bool {
    gesture
        .current_event_device()
        .is_some_and(|d| d.source() == gdk::InputSource::Touchscreen)
}
