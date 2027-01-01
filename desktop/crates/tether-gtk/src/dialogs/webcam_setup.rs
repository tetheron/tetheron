// SPDX-License-Identifier: GPL-3.0-or-later
//! "Virtual camera" dialog (Milestone 4.3, ADR-0019): the machine-side
//! set-up of the phone webcam, driven by `Daemon1.WebcamSetupState`. Says
//! what a virtual camera is, shows the install command when the kernel
//! module is missing, runs `SetUpWebcam` (`load` / `persist` / `remove`,
//! each behind the system's password prompt) and `RefreshWebcamSetup`, and
//! shows the daemon's detail text when something fails.
//!
//! Opened from the "Virtual camera" row of a phone, or by switching a
//! phone's webcam on while the machine is not ready; in that case the
//! switch is turned on once the set-up has finished.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::webcam::{
    install_command, is_cancelled, set_up_action, setup_view, BootChoice, CAMERA_LABEL,
};
use crate::backend::{WebcamSetupAction, WebcamSetupState};
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct WebcamSetupDialog {
        /// The phone whose switch led here; turned on when set-up is done.
        pub pending: RefCell<Option<DeviceObject>>,
        /// A `SetUpWebcam` / `RefreshWebcamSetup` call is in flight.
        pub running: Cell<bool>,
        /// The last set-up failure, in the daemon's words.
        pub error: RefCell<String>,

        pub icon: gtk::Image,
        pub title: gtk::Label,
        pub description: gtk::Label,
        pub command_box: gtk::Box,
        pub copy: gtk::Button,
        pub detail: gtk::Label,
        pub error_label: gtk::Label,
        pub boot_group: adw::PreferencesGroup,
        /// "Create it at every start" for the next "Set up".
        pub choice_row: adw::SwitchRow,
        /// The same question once the camera exists, as an action.
        pub boot_row: adw::ActionRow,
        pub boot_button: gtk::Button,
        pub spinner: gtk::Spinner,
        pub check: gtk::Button,
        pub set_up: gtk::Button,
        pub note: gtk::Label,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for WebcamSetupDialog {
        const NAME: &'static str = "TetherWebcamSetupDialog";
        type Type = super::WebcamSetupDialog;
        type ParentType = adw::Dialog;
    }

    impl ObjectImpl for WebcamSetupDialog {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }
    }
    impl WidgetImpl for WebcamSetupDialog {}
    impl AdwDialogImpl for WebcamSetupDialog {}
}

glib::wrapper! {
    pub struct WebcamSetupDialog(ObjectSubclass<imp::WebcamSetupDialog>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl WebcamSetupDialog {
    pub fn new() -> Self {
        let dialog: Self = glib::Object::builder()
            .property("title", gettext("Virtual camera"))
            // The content changes with the state; the dialog follows it.
            .property("follows-content-size", true)
            .build();
        dialog.refresh();
        dialog
    }

    /// Switch this phone's webcam on once the virtual camera is ready.
    pub fn set_pending(&self, dev: Option<&DeviceObject>) {
        let imp = self.imp();
        *imp.pending.borrow_mut() = dev.cloned();
        self.refresh();
        // Start on an action, not on a switch.
        self.focus_action();
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        root.set_width_request(432);
        root.set_margin_top(6);
        root.set_margin_bottom(24);
        root.set_margin_start(24);
        root.set_margin_end(24);

        imp.icon.set_icon_name(Some("camera-web-symbolic"));
        imp.icon.set_pixel_size(64);
        imp.icon.add_css_class("webcam-setup-icon");
        imp.icon.set_margin_bottom(6);
        root.append(&imp.icon);

        // What this is, in plain words.
        let intro = gtk::Label::new(Some(&gettext(
            "Video call apps only offer cameras that belong to this computer. A virtual camera \
             is a stand-in camera that Tetheron adds to the computer and fills with the phone's \
             picture, so every app can choose it like an ordinary webcam.",
        )));
        intro.set_wrap(true);
        intro.set_justify(gtk::Justification::Center);
        intro.set_max_width_chars(46);
        root.append(&intro);

        imp.title.add_css_class("title-4");
        imp.title.set_wrap(true);
        imp.title.set_justify(gtk::Justification::Center);
        imp.title.set_margin_top(12);
        root.append(&imp.title);

        imp.description.set_wrap(true);
        imp.description.set_justify(gtk::Justification::Center);
        imp.description.set_max_width_chars(46);
        imp.description.add_css_class("dim-label");
        root.append(&imp.description);

        // The install command, with a copy button.
        imp.command_box
            .set_orientation(gtk::Orientation::Horizontal);
        imp.command_box.set_spacing(6);
        imp.command_box.add_css_class("card");
        imp.command_box.add_css_class("webcam-command");
        // The box is hidden where there is no command for this distribution.
        let install_command = install_command().unwrap_or_default();
        let command = gtk::Label::new(Some(install_command));
        command.add_css_class("monospace");
        command.set_selectable(true);
        command.set_wrap(true);
        command.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        command.set_xalign(0.0);
        command.set_hexpand(true);
        imp.command_box.append(&command);
        imp.copy.set_icon_name("edit-copy-symbolic");
        imp.copy
            .set_tooltip_text(Some(&gettext("Copy the command")));
        imp.copy.set_valign(gtk::Align::Center);
        imp.copy.add_css_class("flat");
        let d = self.clone();
        imp.copy.connect_clicked(move |button| {
            d.clipboard().set_text(install_command);
            // Say so on the button: a toast would sit behind this dialog.
            button.set_icon_name("object-select-symbolic");
            // Translators: tooltip of the copy button after the command was copied.
            button.set_tooltip_text(Some(&gettext("Copied")));
            let weak = button.downgrade();
            glib::timeout_add_local_once(Duration::from_millis(1_800), move || {
                if let Some(b) = weak.upgrade() {
                    b.set_icon_name("edit-copy-symbolic");
                    b.set_tooltip_text(Some(&gettext("Copy the command")));
                }
            });
        });
        imp.command_box.append(&imp.copy);
        root.append(&imp.command_box);

        // The daemon's own words (reason, next step).
        imp.detail.set_wrap(true);
        imp.detail.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        imp.detail.set_justify(gtk::Justification::Center);
        imp.detail.set_max_width_chars(46);
        // Selectable with the mouse (it may hold a command), but not a focus
        // stop: a focused label selects all of its text.
        imp.detail.set_selectable(true);
        imp.detail.set_can_focus(false);
        imp.detail.add_css_class("caption");
        root.append(&imp.detail);

        imp.error_label.set_wrap(true);
        imp.error_label
            .set_wrap_mode(gtk::pango::WrapMode::WordChar);
        imp.error_label.set_justify(gtk::Justification::Center);
        imp.error_label.set_max_width_chars(46);
        imp.error_label.set_selectable(true);
        imp.error_label.set_can_focus(false);
        imp.error_label.add_css_class("error");
        root.append(&imp.error_label);

        // Translators: "it" is the virtual camera; "start" is the start of the computer.
        imp.choice_row
            .set_title(&gettext("Create it at every start"));
        imp.choice_row.set_subtitle(&gettext(
            "Otherwise the virtual camera is gone when this computer restarts.",
        ));
        imp.choice_row.set_subtitle_lines(0);
        // On unless the user says otherwise: without it the webcam is gone
        // after every restart.
        imp.choice_row.set_active(true);
        imp.boot_group.add(&imp.choice_row);

        imp.boot_row.set_subtitle_lines(0);
        imp.boot_button.set_valign(gtk::Align::Center);
        imp.boot_button.add_css_class("pill");
        imp.boot_button.add_css_class("small-pill");
        let d = self.clone();
        imp.boot_button.connect_clicked(move |_| {
            let persistent = TetherApplication::default()
                .daemon_info()
                .is_some_and(|i| i.webcam.persistent);
            d.run(if persistent {
                WebcamSetupAction::Remove
            } else {
                WebcamSetupAction::Persist
            });
        });
        imp.boot_row.add_suffix(&imp.boot_button);
        imp.boot_group.add(&imp.boot_row);
        imp.boot_group.set_margin_top(6);
        root.append(&imp.boot_group);

        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        buttons.set_halign(gtk::Align::Center);
        buttons.set_margin_top(12);
        imp.spinner.set_visible(false);
        buttons.append(&imp.spinner);
        imp.check.set_label(&gettext("Check again"));
        imp.check.add_css_class("pill");
        imp.check.set_tooltip_text(Some(&gettext(
            "Look at this computer again, for example after installing the package",
        )));
        let d = self.clone();
        imp.check.connect_clicked(move |_| d.check_again());
        buttons.append(&imp.check);
        // Translators: button (verb): set up the virtual camera.
        imp.set_up.set_label(&gettext("Set up"));
        imp.set_up.add_css_class("pill");
        imp.set_up.add_css_class("suggested-action");
        imp.set_up.set_tooltip_text(Some(&gettext(
            "Add the virtual camera (asks for your password)",
        )));
        let d = self.clone();
        imp.set_up.connect_clicked(move |_| {
            let setup = TetherApplication::default()
                .daemon_info()
                .unwrap_or_default()
                .webcam;
            d.run(set_up_action(&setup, d.imp().choice_row.is_active()));
        });
        buttons.append(&imp.set_up);
        root.append(&buttons);

        imp.note.set_wrap(true);
        imp.note.set_justify(gtk::Justification::Center);
        imp.note.set_max_width_chars(50);
        imp.note.add_css_class("dim-label");
        imp.note.add_css_class("caption");
        imp.note.set_margin_top(6);
        root.append(&imp.note);

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&root)
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&scroller));
        self.set_child(Some(&toolbar));
    }

    /// Re-render from `Daemon1.Webcam*`. Called when the daemon's
    /// properties change.
    pub fn refresh(&self) {
        let imp = self.imp();
        let app = TetherApplication::default();
        let setup = app.daemon_info().unwrap_or_default().webcam;
        let running = imp.running.get();

        // Came here from a phone's switch: finish what it asked for.
        if setup.state == WebcamSetupState::Ready && !running {
            let pending = imp.pending.borrow_mut().take();
            if let Some(dev) = pending {
                app.set_webcam(&dev, true);
                app.toast(&gettext(
                    "The virtual camera is ready. Switching the webcam on…",
                ));
                self.close();
                return;
            }
        }

        let view = setup_view(&setup);
        let ready = setup.state == WebcamSetupState::Ready;
        if ready {
            imp.icon.add_css_class("success");
        } else {
            imp.icon.remove_css_class("success");
        }
        imp.title.set_text(&view.title);
        imp.description.set_text(&if running {
            gettext("Waiting for the password prompt…")
        } else {
            view.description.clone()
        });
        imp.command_box.set_visible(view.show_command);

        // The daemon's reason or next step; nothing to add once it works.
        let detail = setup.detail.trim();
        imp.detail.set_visible(!ready && !detail.is_empty());
        imp.detail.set_text(detail);
        let error = imp.error.borrow().clone();
        imp.error_label.set_visible(!error.is_empty());
        imp.error_label.set_text(&error);

        imp.boot_group.set_visible(view.boot != BootChoice::Hidden);
        imp.choice_row.set_visible(view.boot == BootChoice::Choose);
        imp.choice_row.set_sensitive(!running);
        imp.boot_row.set_visible(matches!(
            view.boot,
            BootChoice::Enable | BootChoice::Disable
        ));
        imp.boot_button.set_sensitive(!running);
        match view.boot {
            BootChoice::Enable => {
                // Translators: state of the virtual camera: it exists only until the
                // computer restarts.
                imp.boot_row
                    .set_title(&gettext("Only until the next restart"));
                imp.boot_row.set_subtitle(&gettext(
                    "Tetheron can create the virtual camera at every start, so it is always \
                     there.",
                ));
                // Translators: button: create the virtual camera at every start.
                imp.boot_button.set_label(&gettext("Always create"));
                imp.boot_button.set_tooltip_text(Some(&gettext(
                    "Create the virtual camera at every start (asks for your password)",
                )));
            }
            BootChoice::Disable => {
                // Translators: state of the virtual camera.
                imp.boot_row.set_title(&gettext("Created at every start"));
                imp.boot_row.set_subtitle(&gettext(
                    "Stopping this removes what Tetheron added to the system. The camera that \
                     exists now stays until the next restart.",
                ));
                // Translators: button: stop creating the virtual camera at every start.
                imp.boot_button.set_label(&gettext("Stop"));
                imp.boot_button.set_tooltip_text(Some(&gettext(
                    "No longer create the virtual camera at start (asks for your password)",
                )));
            }
            BootChoice::Choose | BootChoice::Hidden => {}
        }

        imp.spinner.set_visible(running);
        imp.spinner.set_spinning(running);
        imp.set_up.set_visible(view.can_set_up);
        imp.set_up.set_sensitive(!running);
        imp.check.set_sensitive(!running);
        // Where nothing can be set up, checking again is the way forward.
        if view.can_set_up || ready {
            imp.check.remove_css_class("suggested-action");
        } else {
            imp.check.add_css_class("suggested-action");
        }

        // Translators: {camera} is the name of the virtual camera as apps list it.
        let mut note = gettext_f(
            "Call apps list “{camera}” only while a phone's webcam switch is on. Switch \
             it on before you open the camera list in the app.",
            &[("camera", &CAMERA_LABEL)],
        );
        if let Some(dev) = imp.pending.borrow().as_ref() {
            if !ready {
                // Translators: {device} is the name of a phone, {camera} the name
                // of the virtual camera as apps list it.
                note = gettext_f(
                    "The webcam of {device} switches on when this is done. Call apps list \
                     “{camera}” only while a phone's webcam switch is on. Switch it on before \
                     you open the camera list in the app.",
                    &[("device", &dev.name()), ("camera", &CAMERA_LABEL)],
                );
            }
        }
        imp.note.set_text(&note);
    }

    /// `SetUpWebcam(action)` with feedback.
    fn run(&self, action: WebcamSetupAction) {
        let imp = self.imp();
        if imp.running.replace(true) {
            return;
        }
        imp.error.borrow_mut().clear();
        self.refresh();
        let app = TetherApplication::default();
        let backend = app.backend();
        let dialog = self.clone();
        glib::spawn_future_local(async move {
            let res = backend.set_up_webcam(action).await;
            let imp = dialog.imp();
            imp.running.set(false);
            match res {
                Ok(()) => {}
                // A dismissed password prompt is not a failure.
                Err(e) if is_cancelled(&e) => {}
                Err(e) => {
                    *imp.error.borrow_mut() = match action {
                        WebcamSetupAction::Remove => {
                            gettext_f("That did not work: {error}", &[("error", &e)])
                        }
                        _ => gettext_f("The set-up did not finish: {error}", &[("error", &e)]),
                    };
                }
            }
            dialog.refresh();
            dialog.focus_action();
        });
    }

    /// Put the focus on the action that moves things forward.
    fn focus_action(&self) {
        let imp = self.imp();
        self.set_focus(Some(if imp.set_up.is_visible() {
            &imp.set_up
        } else {
            &imp.check
        }));
    }

    /// `RefreshWebcamSetup()`.
    fn check_again(&self) {
        let imp = self.imp();
        if imp.running.get() {
            return;
        }
        imp.error.borrow_mut().clear();
        let backend = TetherApplication::default().backend();
        let dialog = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.refresh_webcam_setup().await {
                *dialog.imp().error.borrow_mut() =
                    gettext_f("Could not check: {error}", &[("error", &e)]);
            }
            dialog.refresh();
        });
    }

    /// Close without asking (the daemon went away).
    pub fn close_now(&self) {
        self.imp().pending.borrow_mut().take();
        self.force_close();
    }
}

impl Default for WebcamSetupDialog {
    fn default() -> Self {
        Self::new()
    }
}
