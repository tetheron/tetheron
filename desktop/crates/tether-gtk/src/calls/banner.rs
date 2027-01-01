// SPDX-License-Identifier: GPL-3.0-or-later
//! Incoming-call banner: a compact undecorated window with the caller,
//! SIM, *Decline* (red), *Answer* (green), *Silence* and — when the PC is the
//! phone's hands-free device — *Answer on PC* / *Answer on phone*.
//!
//! On X11 it is kept above other windows and moved to the top-right corner
//! with `wmctrl` when available (GTK 4 has no API for either); on Wayland it
//! is a normal small window that presents itself. The daemon posts the
//! freedesktop notification with Answer/Decline in parallel; whichever is
//! used, the banner closes when the call leaves `ringing`.

use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::calls::{sim_label, sim_short_label};
use crate::backend::{AudioTarget, BtState, Call};
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;
use crate::widgets::avatar;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct IncomingCallBanner {
        pub device: OnceCell<DeviceObject>,
        pub call: RefCell<Call>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub avatar: OnceCell<adw::Avatar>,
        pub context: gtk::Label,
        pub name: gtk::Label,
        pub detail: gtk::Label,
        pub silence: gtk::Button,
        pub decline: gtk::Button,
        pub answer: gtk::Button,
        pub answer_label: gtk::Label,
        pub alt_answer: gtk::Button,
        pub note: gtk::Label,
        pub busy: Cell<bool>,
        pub silenced: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for IncomingCallBanner {
        const NAME: &'static str = "TetherIncomingCallBanner";
        type Type = super::IncomingCallBanner;
        type ParentType = adw::Window;
    }

    impl ObjectImpl for IncomingCallBanner {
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
    impl WidgetImpl for IncomingCallBanner {}
    impl WindowImpl for IncomingCallBanner {}
    impl AdwWindowImpl for IncomingCallBanner {}
}

glib::wrapper! {
    pub struct IncomingCallBanner(ObjectSubclass<imp::IncomingCallBanner>)
        @extends adw::Window, gtk::Window, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native,
                    gtk::Root, gtk::ShortcutManager;
}

impl IncomingCallBanner {
    pub fn new(app: &TetherApplication, device: &DeviceObject, call: &Call) -> Self {
        let banner: Self = glib::Object::builder()
            .property("application", app)
            .property(
                "title",
                // Translators: window title; {caller} is a contact name or a
                // phone number.
                gettext_f("Incoming call from {caller}", &[("caller", &call.title())]),
            )
            .property("decorated", false)
            .property("resizable", false)
            .property("default-width", 400)
            .build();
        let imp = banner.imp();
        imp.device.set(device.clone()).expect("fresh banner");
        *imp.call.borrow_mut() = call.clone();
        let weak = banner.downgrade();
        let id = device.connect_notify_local(None, move |_, pspec| {
            if matches!(pspec.name(), "bt-state" | "name") {
                if let Some(b) = weak.upgrade() {
                    b.refresh();
                }
            }
        });
        imp.handlers.borrow_mut().push(id);
        banner.refresh();
        banner
    }

    pub fn call_id(&self) -> String {
        self.imp().call.borrow().id.clone()
    }

    /// The call dict changed (still ringing).
    pub fn set_call(&self, call: &Call) {
        if *self.imp().call.borrow() != *call {
            *self.imp().call.borrow_mut() = call.clone();
            self.refresh();
        }
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.add_css_class("call-banner-window");

        let root = gtk::Box::new(gtk::Orientation::Vertical, 14);
        root.add_css_class("call-banner");

        // --- Caller -------------------------------------------------------------
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let av = adw::Avatar::new(56, None, true);
        av.set_valign(gtk::Align::Center);
        top.append(&av);
        imp.avatar.set(av).expect("fresh banner");

        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.set_hexpand(true);
        texts.set_valign(gtk::Align::Center);
        imp.context.add_css_class("caption");
        imp.context.add_css_class("call-banner-context");
        imp.context.set_xalign(0.0);
        imp.context.set_ellipsize(gtk::pango::EllipsizeMode::End);
        texts.append(&imp.context);
        imp.name.add_css_class("title-3");
        imp.name.set_xalign(0.0);
        imp.name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        texts.append(&imp.name);
        imp.detail.add_css_class("dim-label");
        imp.detail.set_xalign(0.0);
        imp.detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
        texts.append(&imp.detail);
        top.append(&texts);

        let corner = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        corner.set_valign(gtk::Align::Start);
        imp.silence.set_icon_name("audio-volume-muted-symbolic");
        imp.silence.add_css_class("flat");
        imp.silence.add_css_class("circular");
        imp.silence.set_tooltip_text(Some(&gettext(
            "Silence the ringer (the call keeps ringing silently)",
        )));
        let b = self.clone();
        imp.silence.connect_clicked(move |_| b.silence());
        corner.append(&imp.silence);
        let hide = gtk::Button::from_icon_name("window-close-symbolic");
        hide.add_css_class("flat");
        hide.add_css_class("circular");
        hide.set_tooltip_text(Some(&gettext("Hide (the phone keeps ringing)")));
        let b = self.clone();
        hide.connect_clicked(move |_| b.close());
        corner.append(&hide);
        top.append(&corner);
        root.append(&top);

        // --- Actions --------------------------------------------------------------
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        actions.set_homogeneous(true);
        imp.decline.add_css_class("pill");
        imp.decline.add_css_class("call-decline");
        imp.decline
            .set_child(Some(&icon_label("call-stop-symbolic", &gettext("Decline"))));
        imp.decline
            .set_tooltip_text(Some(&gettext("Decline the call")));
        let b = self.clone();
        imp.decline.connect_clicked(move |_| b.decline());
        actions.append(&imp.decline);

        imp.answer.add_css_class("pill");
        imp.answer.add_css_class("call-accept");
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        content.set_halign(gtk::Align::Center);
        content.append(&gtk::Image::from_icon_name("call-start-symbolic"));
        content.append(&imp.answer_label);
        imp.answer.set_child(Some(&content));
        let b = self.clone();
        imp.answer.connect_clicked(move |_| b.answer(true));
        actions.append(&imp.answer);
        root.append(&actions);

        let foot = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        imp.note.add_css_class("caption");
        imp.note.add_css_class("dim-label");
        imp.note.set_xalign(0.0);
        imp.note.set_hexpand(true);
        imp.note.set_wrap(true);
        foot.append(&imp.note);
        imp.alt_answer.set_label(&gettext("Answer on phone"));
        imp.alt_answer.add_css_class("flat");
        imp.alt_answer.add_css_class("small-pill");
        imp.alt_answer
            .set_tooltip_text(Some(&gettext("Answer and keep the audio on the phone")));
        let b = self.clone();
        imp.alt_answer.connect_clicked(move |_| b.answer(false));
        foot.append(&imp.alt_answer);
        root.append(&foot);

        // The banner pops up while the user may be typing elsewhere and some
        // window managers focus new windows: a stray Enter/Space must not
        // answer or decline. Mouse only (plus Escape to hide).
        for b in [
            &imp.silence,
            &hide,
            &imp.decline,
            &imp.answer,
            &imp.alt_answer,
        ] {
            b.set_can_focus(false);
        }

        let handle = gtk::WindowHandle::new();
        handle.set_child(Some(&root));
        self.set_content(Some(&handle));

        // Escape hides the banner (the phone keeps ringing).
        let keys = gtk::EventControllerKey::new();
        let b = self.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                b.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.add_controller(keys);

        self.connect_map(|w| {
            let w = w.clone();
            // Wait for the WM to manage the window before restacking it.
            glib::timeout_add_local_once(std::time::Duration::from_millis(120), move || {
                super::x11::keep_above_top_right(w.upcast_ref());
            });
        });
    }

    /// Answering plays on the PC when it is the phone's hands-free device.
    fn answer_on_pc_default(&self) -> bool {
        self.device().bt_state_enum() == BtState::Connected
    }

    fn refresh(&self) {
        let imp = self.imp();
        let call = imp.call.borrow().clone();
        let dev = self.device();
        let snap = dev.snapshot();
        let title = call.title();
        if let Some(av) = imp.avatar.get() {
            avatar::update(
                av,
                if call.display_name.is_empty() {
                    ""
                } else {
                    &title
                },
                &call.photo_path,
                false,
            );
        }
        imp.context.set_text(&if imp.silenced.get() {
            // Translators: {device} is the name of a phone; "silenced" means
            // the ringer was silenced.
            gettext_f(
                "Incoming call · {device} · silenced",
                &[("device", &snap.name)],
            )
        } else {
            // Translators: {device} is the name of a phone.
            gettext_f("Incoming call · {device}", &[("device", &snap.name)])
        });
        imp.name.set_text(&title);
        let mut detail: Vec<String> = Vec::new();
        let sub = call.subtitle();
        if !sub.is_empty() {
            detail.push(sub);
        }
        // Carrier names make the line too long for the compact banner.
        let short = sim_short_label(&snap.sims, call.sub_id);
        if !short.is_empty() {
            detail.push(short);
            imp.detail
                .set_tooltip_text(Some(&sim_label(&snap.sims, call.sub_id)));
        }
        imp.detail.set_text(&detail.join(" · "));
        imp.detail.set_visible(!detail.is_empty());

        let on_pc = self.answer_on_pc_default();
        imp.answer_label.set_text(&if on_pc {
            gettext("Answer on PC")
        } else {
            // Translators: button (verb): answer the incoming call.
            gettext("Answer")
        });
        imp.answer.set_tooltip_text(Some(&if on_pc {
            gettext("Answer and talk through this PC")
        } else {
            gettext("Answer the call; audio stays on the phone")
        }));
        imp.alt_answer.set_visible(on_pc);
        imp.note.set_text(&if on_pc {
            String::new()
        } else if dev.call_caps().bluetooth {
            gettext("Audio stays on the phone. Set up call audio on the Calls tab to talk through this PC.")
        } else {
            gettext("Audio stays on the phone.")
        });
        imp.note.set_visible(!on_pc);
        let can = snap.can_control_calls && snap.connected;
        for b in [&imp.answer, &imp.decline, &imp.alt_answer] {
            b.set_sensitive(can && !imp.busy.get());
        }
        imp.silence
            .set_sensitive(can && !imp.busy.get() && !imp.silenced.get());
        if !snap.can_control_calls {
            // Translators: "Phone" is the name of the Android permission.
            imp.note.set_text(&gettext(
                "The phone does not allow Tetheron to answer calls (grant the Phone permission).",
            ));
            imp.note.set_visible(true);
        }
    }

    fn set_busy(&self, busy: bool) {
        self.imp().busy.set(busy);
        self.refresh();
    }

    fn answer(&self, on_pc: bool) {
        let target = if !self.answer_on_pc_default() {
            None
        } else if on_pc {
            Some(AudioTarget::Pc)
        } else {
            Some(AudioTarget::Phone)
        };
        self.set_busy(true);
        let b = self.clone();
        TetherApplication::default().answer_call(
            &self.device(),
            &self.call_id(),
            target,
            move |ok| {
                if !ok {
                    b.set_busy(false);
                }
            },
        );
    }

    fn decline(&self) {
        self.set_busy(true);
        let app = TetherApplication::default();
        let backend = app.backend();
        let (dev, call_id) = (self.device().id(), self.call_id());
        let b = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.reject_call(&dev, &call_id).await {
                app.toast(&gettext_f(
                    "Could not decline the call: {error}",
                    &[("error", &e)],
                ));
                b.set_busy(false);
            }
        });
    }

    fn silence(&self) {
        let app = TetherApplication::default();
        let backend = app.backend();
        let (dev, call_id) = (self.device().id(), self.call_id());
        let b = self.clone();
        self.imp().silence.set_sensitive(false);
        glib::spawn_future_local(async move {
            match backend.silence_call(&dev, &call_id).await {
                Ok(()) => {
                    b.imp().silenced.set(true);
                    b.imp()
                        .silence
                        .set_tooltip_text(Some(&gettext("Ringer silenced")));
                    b.refresh();
                }
                Err(e) => {
                    app.toast(&gettext_f(
                        "Could not silence the call: {error}",
                        &[("error", &e)],
                    ));
                    b.imp().silence.set_sensitive(true);
                }
            }
        });
    }
}

fn icon_label(icon: &str, label: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    b.set_halign(gtk::Align::Center);
    b.append(&gtk::Image::from_icon_name(icon));
    b.append(&gtk::Label::new(Some(label)));
    b
}
