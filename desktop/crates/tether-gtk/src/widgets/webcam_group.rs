// SPDX-License-Identifier: GPL-3.0-or-later
//! `WebcamGroup`: the "Webcam" section of a phone's overview (Milestone
//! 4.3). A switch for `Device1.Webcam` with the state in words, the
//! machine's virtual camera with the way into its set-up, and, while the
//! switch is on, the camera choice, rotation, mirroring, torch and zoom
//! (each applied at once through `ConfigureWebcam`) plus a line about what
//! is streaming.
//!
//! Shown only when the phone's helper can open a camera (ability `camera`)
//! and the daemon knows about webcams.

use std::cell::{Cell, OnceCell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::webcam::{
    camera_choices, rotated, rotation_label, selected_camera, selected_camera_index, setup_summary,
    webcam_info_text, webcam_text, webcam_visible, zoom_label, CameraChoice,
};
use crate::backend::{WebcamConfig, WebcamSetupState, WebcamState};
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;

/// How long the zoom slider rests before its value is sent.
const ZOOM_DEBOUNCE: Duration = Duration::from_millis(150);

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct WebcamGroup {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        /// Rows are being set from the snapshot, not by the user.
        pub updating: Cell<bool>,
        /// The entries the camera chooser currently lists.
        pub choices: RefCell<Vec<CameraChoice>>,
        /// The rotation last shown or asked for.
        pub rotation: Cell<u32>,
        /// A zoom value waiting to be sent.
        pub zoom_timer: RefCell<Option<glib::SourceId>>,

        pub switch_row: adw::SwitchRow,
        pub spinner: gtk::Spinner,
        pub setup_row: adw::ActionRow,
        pub setup_button: gtk::Button,
        pub setup_arrow: gtk::Image,
        pub camera_row: adw::ComboRow,
        pub rotate_row: adw::ActionRow,
        pub flip_row: adw::SwitchRow,
        pub torch_row: adw::SwitchRow,
        pub zoom_row: adw::ActionRow,
        pub zoom_scale: gtk::Scale,
        pub zoom_value: gtk::Label,
        pub info_row: adw::ActionRow,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for WebcamGroup {
        const NAME: &'static str = "TetherWebcamGroup";
        type Type = super::WebcamGroup;
        type ParentType = adw::PreferencesGroup;
    }

    impl ObjectImpl for WebcamGroup {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }

        fn dispose(&self) {
            if let Some(id) = self.zoom_timer.borrow_mut().take() {
                id.remove();
            }
            if let Some(dev) = self.device.get() {
                for id in self.handlers.borrow_mut().drain(..) {
                    dev.disconnect(id);
                }
            }
        }
    }
    impl WidgetImpl for WebcamGroup {}
    impl PreferencesGroupImpl for WebcamGroup {}
}

glib::wrapper! {
    pub struct WebcamGroup(ObjectSubclass<imp::WebcamGroup>)
        @extends adw::PreferencesGroup, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl WebcamGroup {
    pub fn new(device: &DeviceObject) -> Self {
        let group: Self = glib::Object::new();
        let imp = group.imp();
        imp.device.set(device.clone()).expect("fresh group");
        // The device's webcam properties and the machine's virtual camera…
        let weak = group.downgrade();
        let id = device.connect_webcam_changed(move |_| {
            if let Some(g) = weak.upgrade() {
                g.refresh();
            }
        });
        imp.handlers.borrow_mut().push(id);
        // …the helper's state and abilities…
        let weak = group.downgrade();
        let id = device.connect_enhanced_changed(move |_| {
            if let Some(g) = weak.upgrade() {
                g.refresh();
            }
        });
        imp.handlers.borrow_mut().push(id);
        // …and whether the phone is there at all.
        let weak = group.downgrade();
        let id = device.connect_notify_local(Some("connected"), move |_, _| {
            if let Some(g) = weak.upgrade() {
                g.refresh();
            }
        });
        imp.handlers.borrow_mut().push(id);
        group.refresh();
        group
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.set_title(&gettext("Webcam"));

        // --- The switch --------------------------------------------------------
        imp.switch_row.set_title(&gettext("Use as webcam"));
        imp.switch_row.set_subtitle_lines(0);
        imp.switch_row
            .add_prefix(&gtk::Image::from_icon_name("camera-web-symbolic"));
        imp.spinner.set_visible(false);
        imp.spinner.set_valign(gtk::Align::Center);
        imp.switch_row.add_suffix(&imp.spinner);
        let group = self.clone();
        imp.switch_row
            .connect_active_notify(move |row| group.switch_toggled(row.is_active()));
        self.add(&imp.switch_row);

        // --- The machine's virtual camera ----------------------------------------
        imp.setup_row.set_title(&gettext("Virtual camera"));
        imp.setup_row.set_subtitle_lines(0);
        imp.setup_row
            .add_prefix(&gtk::Image::from_icon_name("computer-symbolic"));
        imp.setup_row.set_activatable(true);
        imp.setup_button.set_label(&gettext("Set up…"));
        imp.setup_button.set_valign(gtk::Align::Center);
        imp.setup_button.add_css_class("pill");
        imp.setup_button.add_css_class("small-pill");
        imp.setup_button.add_css_class("suggested-action");
        imp.setup_button.set_tooltip_text(Some(&gettext(
            "Add the virtual camera that call apps on this computer will see",
        )));
        imp.setup_button
            .connect_clicked(|_| TetherApplication::default().show_webcam_setup(None));
        imp.setup_row.add_suffix(&imp.setup_button);
        imp.setup_arrow.set_icon_name(Some("go-next-symbolic"));
        imp.setup_row.add_suffix(&imp.setup_arrow);
        imp.setup_row
            .connect_activated(|_| TetherApplication::default().show_webcam_setup(None));
        self.add(&imp.setup_row);

        // --- Picture controls ----------------------------------------------------
        imp.camera_row.set_title(&gettext("Camera"));
        let group = self.clone();
        imp.camera_row.connect_selected_notify(move |row| {
            let imp = group.imp();
            if imp.updating.get() {
                return;
            }
            let value = imp
                .choices
                .borrow()
                .get(row.selected() as usize)
                .map(|c| c.value.clone());
            if let Some(camera) = value {
                group.configure(WebcamConfig {
                    camera: Some(camera),
                    ..Default::default()
                });
            }
        });
        self.add(&imp.camera_row);

        imp.rotate_row.set_title(&gettext("Rotation"));
        for (icon, tooltip, clockwise) in [
            (
                "object-rotate-left-symbolic",
                gettext("Turn the picture a quarter anticlockwise"),
                false,
            ),
            (
                "object-rotate-right-symbolic",
                gettext("Turn the picture a quarter clockwise"),
                true,
            ),
        ] {
            let button = gtk::Button::from_icon_name(icon);
            button.set_tooltip_text(Some(&tooltip));
            button.set_valign(gtk::Align::Center);
            button.add_css_class("flat");
            let group = self.clone();
            button.connect_clicked(move |_| {
                let imp = group.imp();
                let rotation = rotated(imp.rotation.get(), clockwise);
                // Remembered at once, so two quick presses make a half turn.
                imp.rotation.set(rotation);
                imp.rotate_row.set_subtitle(&rotation_label(rotation));
                group.configure(WebcamConfig {
                    rotation: Some(rotation),
                    ..Default::default()
                });
            });
            imp.rotate_row.add_suffix(&button);
        }
        self.add(&imp.rotate_row);

        imp.flip_row.set_title(&gettext("Mirror the picture"));
        imp.flip_row.set_subtitle(&gettext("Swap left and right"));
        let group = self.clone();
        imp.flip_row.connect_active_notify(move |row| {
            if group.imp().updating.get() {
                return;
            }
            group.configure(WebcamConfig {
                flip: Some(row.is_active()),
                ..Default::default()
            });
        });
        self.add(&imp.flip_row);

        // Translators: the light next to the phone's camera.
        imp.torch_row.set_title(&gettext("Torch"));
        imp.torch_row
            .set_subtitle(&gettext("The light next to the camera"));
        let group = self.clone();
        imp.torch_row.connect_active_notify(move |row| {
            if group.imp().updating.get() {
                return;
            }
            group.configure(WebcamConfig {
                torch: Some(row.is_active()),
                ..Default::default()
            });
        });
        self.add(&imp.torch_row);

        imp.zoom_row.set_title(&gettext("Zoom"));
        imp.zoom_scale.set_orientation(gtk::Orientation::Horizontal);
        imp.zoom_scale.set_range(1.0, 2.0);
        imp.zoom_scale.set_increments(0.1, 0.5);
        imp.zoom_scale.set_draw_value(false);
        imp.zoom_scale.set_width_request(200);
        imp.zoom_scale.set_valign(gtk::Align::Center);
        imp.zoom_scale.set_tooltip_text(Some(&gettext("Zoom")));
        let group = self.clone();
        imp.zoom_scale.connect_value_changed(move |scale| {
            let imp = group.imp();
            imp.zoom_value.set_text(&zoom_label(scale.value()));
            if !imp.updating.get() {
                group.zoom_changed();
            }
        });
        imp.zoom_value.add_css_class("numeric");
        imp.zoom_value.add_css_class("dim-label");
        imp.zoom_value.set_width_chars(5);
        imp.zoom_value.set_xalign(1.0);
        imp.zoom_row.add_suffix(&imp.zoom_scale);
        imp.zoom_row.add_suffix(&imp.zoom_value);
        self.add(&imp.zoom_row);

        // --- What is streaming (secondary) ----------------------------------------
        imp.info_row.set_title(&gettext("Streaming now"));
        imp.info_row.set_subtitle_lines(0);
        imp.info_row.set_subtitle_selectable(true);
        imp.info_row.add_css_class("property");
        self.add(&imp.info_row);
    }

    /// The user (or a refresh) moved the main switch.
    fn switch_toggled(&self, on: bool) {
        let imp = self.imp();
        if imp.updating.get() {
            return;
        }
        let app = TetherApplication::default();
        let dev = self.device();
        let d = dev.snapshot();
        // Programmatic updates mirror the property; only a change by the
        // user is sent.
        if on == d.webcam {
            return;
        }
        if on {
            let setup = app.daemon_info().unwrap_or_default().webcam;
            // One phone at a time feeds the virtual camera.
            if !setup.owner.is_empty() && setup.owner != d.id {
                let text = match app.device_by_id(&setup.owner).map(|o| o.name()) {
                    // Translators: {device} is the name of another phone.
                    Some(other) => gettext_f(
                        "{device} is the webcam right now. Switch it off there first.",
                        &[("device", &other)],
                    ),
                    None => {
                        gettext("Another phone is the webcam right now. Switch it off there first.")
                    }
                };
                app.toast(&text);
                self.refresh();
                return;
            }
            // Not set up on this computer yet: lead there instead of
            // failing; the dialog switches the webcam on when it is done.
            if setup.state != WebcamSetupState::Ready {
                self.refresh();
                app.show_webcam_setup(Some(&dev));
                return;
            }
        }
        app.set_webcam(&dev, on);
    }

    /// Send the zoom once the slider has rested for a moment.
    fn zoom_changed(&self) {
        let imp = self.imp();
        if let Some(id) = imp.zoom_timer.borrow_mut().take() {
            id.remove();
        }
        let weak = self.downgrade();
        let id = glib::timeout_add_local_once(ZOOM_DEBOUNCE, move || {
            let Some(group) = weak.upgrade() else { return };
            let imp = group.imp();
            imp.zoom_timer.borrow_mut().take();
            let zoom = (imp.zoom_scale.value() * 10.0).round() / 10.0;
            group.configure(WebcamConfig {
                zoom: Some(zoom),
                ..Default::default()
            });
        });
        *imp.zoom_timer.borrow_mut() = Some(id);
    }

    fn configure(&self, config: WebcamConfig) {
        TetherApplication::default().configure_webcam(&self.device(), config);
    }

    /// Re-render from the device snapshot and `Daemon1.Webcam*`.
    pub fn refresh(&self) {
        let imp = self.imp();
        let d = self.device().snapshot();
        let setup = TetherApplication::default()
            .daemon_info()
            .unwrap_or_default()
            .webcam;

        let visible = webcam_visible(&d, &setup);
        self.set_visible(visible);
        if !visible {
            return;
        }
        imp.updating.set(true);

        // The switch. It can always be switched off; switching on needs the
        // phone and a service that can do it.
        imp.switch_row
            .set_subtitle(&glib::markup_escape_text(&webcam_text(&d, &setup)));
        imp.switch_row.set_sensitive(
            d.webcam || (d.connected && setup.state != WebcamSetupState::Unsupported),
        );
        if imp.switch_row.is_active() != d.webcam {
            imp.switch_row.set_active(d.webcam);
        }
        let starting = d.webcam_state == WebcamState::Starting;
        imp.spinner.set_visible(starting);
        imp.spinner.set_spinning(starting);

        // The machine's side.
        let mut summary = setup_summary(&setup);
        if !setup.owner.is_empty() && setup.owner != d.id {
            let other = TetherApplication::default()
                .device_by_id(&setup.owner)
                .map(|o| o.name());
            summary.push_str(" · ");
            summary.push_str(&match other {
                // Translators: follows the state of the virtual camera,
                // as in "Ready · in use by Pixel 8"; {device} is the name
                // of another phone.
                Some(other) => gettext_f("in use by {device}", &[("device", &other)]),
                // Translators: follows the state of the virtual camera,
                // as in "Ready · in use by another phone".
                None => gettext("in use by another phone"),
            });
        }
        imp.setup_row
            .set_subtitle(&glib::markup_escape_text(&summary));
        let can_set_up = matches!(
            setup.state,
            WebcamSetupState::NotInstalled
                | WebcamSetupState::NotLoaded
                | WebcamSetupState::NoDevice
        );
        imp.setup_button.set_visible(can_set_up);
        imp.setup_arrow.set_visible(!can_set_up);

        // Picture controls: only while the switch is on, where their effect
        // can be seen in the call app.
        let controls = d.webcam;
        let camera = selected_camera(&d.cameras, &d.webcam_settings);
        let choices = camera_choices(&d.cameras);
        imp.camera_row.set_visible(controls && choices.len() > 1);
        if *imp.choices.borrow() != choices {
            let labels: Vec<&str> = choices.iter().map(|c| c.label.as_str()).collect();
            imp.camera_row
                .set_model(Some(&gtk::StringList::new(&labels)));
            *imp.choices.borrow_mut() = choices;
        }
        if let Some(i) = selected_camera_index(&d.cameras, &d.webcam_settings.camera) {
            if imp.camera_row.selected() != i as u32 {
                imp.camera_row.set_selected(i as u32);
            }
        }

        imp.rotate_row.set_visible(controls);
        imp.rotation.set(d.webcam_settings.rotation);
        imp.rotate_row
            .set_subtitle(&rotation_label(d.webcam_settings.rotation));

        imp.flip_row.set_visible(controls);
        if imp.flip_row.is_active() != d.webcam_settings.flip {
            imp.flip_row.set_active(d.webcam_settings.flip);
        }

        let has_torch = camera.is_some_and(|c| c.torch);
        imp.torch_row.set_visible(controls && has_torch);
        let torch = has_torch && d.webcam_settings.torch;
        if imp.torch_row.is_active() != torch {
            imp.torch_row.set_active(torch);
        }

        let max_zoom = camera.map_or(1.0, |c| c.max_zoom);
        imp.zoom_row.set_visible(controls && max_zoom > 1.0);
        if max_zoom > 1.0 {
            // Leave the slider alone while the user is moving it.
            if imp.zoom_timer.borrow().is_none() {
                imp.zoom_scale.set_range(1.0, max_zoom);
                imp.zoom_scale
                    .set_value(d.webcam_settings.zoom.clamp(1.0, max_zoom));
            }
            imp.zoom_value.set_text(&zoom_label(imp.zoom_scale.value()));
        }

        for row in [
            imp.camera_row.upcast_ref::<gtk::Widget>(),
            imp.rotate_row.upcast_ref(),
            imp.flip_row.upcast_ref(),
            imp.torch_row.upcast_ref(),
            imp.zoom_row.upcast_ref(),
        ] {
            row.set_sensitive(d.connected);
        }

        // What is streaming.
        let info = webcam_info_text(&d.webcam_info, &setup.device);
        imp.info_row
            .set_visible(d.webcam_state == WebcamState::Streaming && !info.is_empty());
        imp.info_row.set_subtitle(&glib::markup_escape_text(&info));

        imp.updating.set(false);
    }
}
