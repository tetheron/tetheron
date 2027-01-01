// SPDX-License-Identifier: GPL-3.0-or-later
//! In-call window: caller, timer (from `connected_ms`), mute, audio target
//! (PC / Phone / Speaker; PC needs `BtState = connected`), hang up, the
//! documented keypad gap, and the other calls (on hold / waiting). One per
//! device; reopenable from the device page and the tray while a call is live.

use std::cell::{Cell, OnceCell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::calls::{format_call_timer, primary_call, sim_label};
use crate::backend::{AudioTarget, Call, CallStatus};
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;
use crate::util;
use crate::widgets::avatar;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct InCallWindow {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub title: adw::WindowTitle,
        pub avatar: OnceCell<adw::Avatar>,
        pub name: gtk::Label,
        pub detail: gtk::Label,
        pub status: gtk::Label,
        pub audio_note: gtk::Label,
        pub mute: gtk::ToggleButton,
        pub mute_label: gtk::Label,
        pub targets: RefCell<Vec<(AudioTarget, gtk::ToggleButton)>>,
        pub bt_hint: gtk::Label,
        pub others_group: adw::PreferencesGroup,
        pub others: RefCell<Vec<gtk::Widget>>,
        pub hangup: gtk::Button,
        pub controls: gtk::Box,
        /// The call shown in the header.
        pub current: RefCell<Option<Call>>,
        /// Programmatic toggle updates must not send commands.
        pub updating: Cell<bool>,
        /// All calls ended: showing "Call ended" before closing.
        pub ended: Cell<bool>,
        pub last_elapsed_ms: Cell<u64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for InCallWindow {
        const NAME: &'static str = "TetherInCallWindow";
        type Type = super::InCallWindow;
        type ParentType = adw::Window;
    }

    impl ObjectImpl for InCallWindow {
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
    impl WidgetImpl for InCallWindow {}
    impl WindowImpl for InCallWindow {}
    impl AdwWindowImpl for InCallWindow {}
}

glib::wrapper! {
    pub struct InCallWindow(ObjectSubclass<imp::InCallWindow>)
        @extends adw::Window, gtk::Window, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native,
                    gtk::Root, gtk::ShortcutManager;
}

impl InCallWindow {
    pub fn new(app: &TetherApplication, device: &DeviceObject) -> Self {
        let win: Self = glib::Object::builder()
            .property("application", app)
            .property("title", gettext("Call"))
            .property("default-width", 380)
            .property("default-height", 680)
            .build();
        win.set_size_request(320, 460);
        let imp = win.imp();
        imp.device.set(device.clone()).expect("fresh window");
        let weak = win.downgrade();
        let id = device.connect_calls_changed(move |_| {
            if let Some(w) = weak.upgrade() {
                w.refresh();
            }
        });
        imp.handlers.borrow_mut().push(id);
        let weak = win.downgrade();
        let id = device.connect_notify_local(None, move |_, pspec| {
            if matches!(
                pspec.name(),
                "bt-state" | "call-audio" | "connected" | "can-control-calls" | "name"
            ) {
                if let Some(w) = weak.upgrade() {
                    w.refresh();
                }
            }
        });
        imp.handlers.borrow_mut().push(id);

        let weak = win.downgrade();
        glib::timeout_add_local(Duration::from_millis(500), move || {
            let Some(w) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            w.tick();
            glib::ControlFlow::Continue
        });
        win.refresh();
        win
    }

    pub fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.add_css_class("in-call-window");

        let header = adw::HeaderBar::new();
        // Translators: window title (noun): a phone call.
        imp.title.set_title(&gettext("Call"));
        header.set_title_widget(Some(&imp.title));

        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.set_margin_top(18);
        root.set_margin_bottom(24);
        root.set_margin_start(18);
        root.set_margin_end(18);

        // Other calls (on hold / waiting) first, so a waiting call is seen.
        imp.others_group.set_margin_bottom(12);
        imp.others_group.set_visible(false);
        root.append(&imp.others_group);

        let av = adw::Avatar::new(96, None, true);
        av.set_halign(gtk::Align::Center);
        av.set_margin_bottom(6);
        root.append(&av);
        imp.avatar.set(av).expect("fresh window");

        imp.name.add_css_class("title-2");
        imp.name.set_wrap(true);
        imp.name.set_justify(gtk::Justification::Center);
        imp.name.set_max_width_chars(24);
        root.append(&imp.name);
        imp.detail.add_css_class("dim-label");
        imp.detail.set_wrap(true);
        imp.detail.set_justify(gtk::Justification::Center);
        root.append(&imp.detail);

        imp.status.add_css_class("call-timer");
        imp.status.add_css_class("numeric");
        imp.status.set_margin_top(6);
        root.append(&imp.status);
        imp.audio_note.add_css_class("caption");
        imp.audio_note.add_css_class("dim-label");
        root.append(&imp.audio_note);

        // --- Mute + keypad ------------------------------------------------------
        imp.controls.set_orientation(gtk::Orientation::Horizontal);
        imp.controls.set_spacing(28);
        imp.controls.set_halign(gtk::Align::Center);
        imp.controls.set_margin_top(18);

        imp.mute
            .set_icon_name("microphone-sensitivity-muted-symbolic");
        imp.mute.add_css_class("circular");
        imp.mute.add_css_class("call-control");
        imp.mute
            .set_tooltip_text(Some(&gettext("Mute the microphone")));
        let w = self.clone();
        imp.mute.connect_toggled(move |b| {
            if !w.imp().updating.get() {
                w.set_muted(b.is_active());
            }
        });
        // Translators: caption under the microphone button (verb).
        imp.mute_label.set_text(&gettext("Mute"));
        imp.controls
            .append(&labelled(imp.mute.upcast_ref(), &imp.mute_label));

        let keypad = gtk::MenuButton::new();
        keypad.set_icon_name("input-dialpad-symbolic");
        keypad.add_css_class("circular");
        keypad.add_css_class("call-control");
        keypad.set_tooltip_text(Some(&gettext("Keypad (not available, see why)")));
        let pop_label = gtk::Label::new(Some(&gettext(
            "Android only lets the phone's own dialer send touch tones, so Tetheron cannot \
             offer an in-call keypad.\n\nFor menus or PIN codes, use the keypad on the phone.",
        )));
        pop_label.set_wrap(true);
        pop_label.set_max_width_chars(32);
        pop_label.set_margin_top(6);
        pop_label.set_margin_bottom(6);
        pop_label.set_margin_start(6);
        pop_label.set_margin_end(6);
        let heading = gtk::Label::new(Some(&gettext("No in-call keypad")));
        heading.add_css_class("heading");
        heading.set_xalign(0.0);
        heading.set_margin_start(6);
        heading.set_margin_top(6);
        let pop_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pop_box.append(&heading);
        pop_box.append(&pop_label);
        let pop = gtk::Popover::new();
        pop.set_child(Some(&pop_box));
        keypad.set_popover(Some(&pop));
        let keypad_label = gtk::Label::new(Some(&gettext("Keypad")));
        keypad_label.add_css_class("dim-label");
        imp.controls
            .append(&labelled(keypad.upcast_ref(), &keypad_label));
        root.append(&imp.controls);

        // --- Audio target ---------------------------------------------------------
        // Translators: heading above the choice of where the call audio plays.
        let audio_label = gtk::Label::new(Some(&gettext("Audio")));
        audio_label.add_css_class("heading");
        audio_label.set_margin_top(18);
        root.append(&audio_label);
        let targets = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        targets.add_css_class("linked");
        targets.set_halign(gtk::Align::Center);
        targets.set_margin_top(6);
        let mut group: Option<gtk::ToggleButton> = None;
        for t in AudioTarget::ALL {
            let b = gtk::ToggleButton::new();
            let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
            content.set_margin_top(4);
            content.set_margin_bottom(4);
            content.append(&gtk::Image::from_icon_name(t.icon_name()));
            content.append(&gtk::Label::new(Some(&t.label())));
            b.set_child(Some(&content));
            b.set_width_request(84);
            b.add_css_class("audio-target");
            if let Some(g) = &group {
                b.set_group(Some(g));
            } else {
                group = Some(b.clone());
            }
            let w = self.clone();
            b.connect_toggled(move |b| {
                if b.is_active() && !w.imp().updating.get() {
                    w.set_audio(t);
                }
            });
            targets.append(&b);
            imp.targets.borrow_mut().push((t, b));
        }
        root.append(&targets);
        imp.bt_hint.add_css_class("caption");
        imp.bt_hint.add_css_class("dim-label");
        imp.bt_hint.set_wrap(true);
        imp.bt_hint.set_justify(gtk::Justification::Center);
        imp.bt_hint.set_margin_top(4);
        root.append(&imp.bt_hint);

        let clamp = adw::Clamp::builder().maximum_size(420).child(&root).build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&clamp)
            .build();

        // --- Hang up -----------------------------------------------------------------
        imp.hangup.set_icon_name("call-stop-symbolic");
        imp.hangup.add_css_class("circular");
        imp.hangup.add_css_class("call-decline");
        imp.hangup.add_css_class("call-hangup");
        imp.hangup.set_halign(gtk::Align::Center);
        imp.hangup.set_tooltip_text(Some(&gettext("Hang up")));
        imp.hangup.set_margin_top(12);
        imp.hangup.set_margin_bottom(18);
        let w = self.clone();
        imp.hangup.connect_clicked(move |_| w.hang_up_current());

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&scroller));
        toolbar.add_bottom_bar(&imp.hangup);
        self.set_content(Some(&toolbar));
    }

    /// Re-render from the device's call list.
    pub fn refresh(&self) {
        let imp = self.imp();
        let dev = self.device();
        let snap = dev.snapshot();
        imp.title.set_subtitle(&snap.name);
        let live: Vec<Call> = snap
            .calls
            .iter()
            .filter(|c| c.status.is_live())
            .cloned()
            .collect();
        let primary = primary_call(&live).cloned();
        let Some(call) = primary else {
            self.show_ended();
            return;
        };
        imp.ended.set(false);
        self.remove_css_class("ended");
        *imp.current.borrow_mut() = Some(call.clone());
        let title = call.title();
        // Translators: window title; {caller} is a contact name or a phone number.
        self.set_title(Some(&gettext_f(
            "Call with {caller}",
            &[("caller", &title)],
        )));
        imp.title.set_title(&title);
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
        imp.name.set_text(&title);
        let mut detail = Vec::new();
        let sub = call.subtitle();
        if !sub.is_empty() {
            detail.push(sub);
        }
        let sim = sim_label(&snap.sims, call.sub_id);
        if !sim.is_empty() {
            detail.push(sim);
        }
        imp.detail.set_text(&detail.join(" · "));
        imp.detail.set_visible(!detail.is_empty());

        let can = snap.connected && snap.can_control_calls;
        let connected = matches!(call.status, CallStatus::Active | CallStatus::Holding);
        imp.updating.set(true);
        imp.mute.set_active(call.muted);
        imp.mute.set_sensitive(can && connected);
        imp.mute_label.set_text(&if call.muted {
            // Translators: caption under the microphone button while the
            // microphone is muted.
            gettext("Muted")
        } else {
            // Translators: caption under the microphone button (verb).
            gettext("Mute")
        });
        imp.mute.set_icon_name(if call.muted {
            "microphone-sensitivity-muted-symbolic"
        } else {
            "audio-input-microphone-symbolic"
        });
        let bt = snap.bt_state.is_connected();
        let current = call.audio_target();
        for (t, b) in imp.targets.borrow().iter() {
            b.set_active(*t == current);
            let enabled =
                can && call.status != CallStatus::Ringing && (*t != AudioTarget::Pc || bt);
            b.set_sensitive(enabled);
            b.set_tooltip_text(Some(&match t {
                AudioTarget::Pc if !bt => {
                    gettext("Bluetooth call audio is not connected. Set it up on the Calls tab.")
                }
                AudioTarget::Pc => gettext("Talk through this PC's speakers and microphone"),
                AudioTarget::Phone => gettext("Use the phone's earpiece"),
                AudioTarget::Speaker => gettext("Use the phone's loudspeaker"),
            }));
        }
        imp.updating.set(false);
        imp.bt_hint.set_text(&if bt {
            String::new()
        } else if dev.call_caps().bluetooth {
            gettext("To talk through this PC, set up call audio on the Calls tab.")
        } else {
            gettext("Call audio through this PC needs Bluetooth.")
        });
        imp.bt_hint.set_visible(!bt);
        imp.audio_note.set_text(&match (call.status, current) {
            (CallStatus::Dialing, _) => String::new(),
            (_, AudioTarget::Pc) => gettext("Audio on this PC"),
            (_, AudioTarget::Speaker) => gettext("Audio on the phone's speaker"),
            (_, AudioTarget::Phone) => gettext("Audio on the phone"),
        });
        imp.hangup.set_sensitive(can);
        imp.hangup
            .set_tooltip_text(Some(&if call.status == CallStatus::Dialing {
                gettext("Cancel the call")
            } else {
                gettext("Hang up")
            }));

        // Other calls.
        for w in imp.others.borrow_mut().drain(..) {
            imp.others_group.remove(&w);
        }
        let others: Vec<&Call> = live.iter().filter(|c| c.id != call.id).collect();
        imp.others_group.set_visible(!others.is_empty());
        for other in others {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&other.title()))
                .subtitle(other.status.label())
                .build();
            row.add_prefix(&avatar::make(
                32,
                if other.display_name.is_empty() {
                    ""
                } else {
                    &other.display_name
                },
                &other.photo_path,
                false,
            ));
            if other.status == CallStatus::Ringing {
                let answer = gtk::Button::from_icon_name("call-start-symbolic");
                answer.add_css_class("circular");
                answer.add_css_class("call-accept");
                answer.set_valign(gtk::Align::Center);
                answer.set_tooltip_text(Some(&gettext("Answer (puts the current call on hold)")));
                let (dev2, id) = (dev.clone(), other.id.clone());
                answer.connect_clicked(move |_| {
                    TetherApplication::default().answer_call(&dev2, &id, None, |_| {});
                });
                row.add_suffix(&answer);
            }
            let end = gtk::Button::from_icon_name("call-stop-symbolic");
            end.add_css_class("circular");
            end.add_css_class("call-decline");
            end.set_valign(gtk::Align::Center);
            end.set_sensitive(can);
            let ringing = other.status == CallStatus::Ringing;
            end.set_tooltip_text(Some(&if ringing {
                gettext("Decline")
            } else {
                gettext("Hang up")
            }));
            let w = self.clone();
            let id = other.id.clone();
            end.connect_clicked(move |_| w.end_call(&id, ringing));
            row.add_suffix(&end);
            imp.others_group.add(&row);
            imp.others.borrow_mut().push(row.upcast());
        }
        self.tick();
    }

    /// Update the timer label.
    fn tick(&self) {
        let imp = self.imp();
        if imp.ended.get() {
            return;
        }
        let Some(call) = imp.current.borrow().clone() else {
            return;
        };
        let text = match call.status {
            CallStatus::Dialing => gettext("Calling…"),
            CallStatus::Ringing => gettext("Incoming call"),
            // Translators: {time} is the duration of the call so far, such as
            // "1:05".
            CallStatus::Holding => gettext_f(
                "On hold · {time}",
                &[("time", &format_call_timer(call.elapsed_ms(util::now_ms())))],
            ),
            CallStatus::Active => {
                let ms = call.elapsed_ms(util::now_ms());
                imp.last_elapsed_ms.set(ms);
                format_call_timer(ms)
            }
            CallStatus::Ended => gettext("Call ended"),
        };
        imp.status.set_text(&text);
    }

    /// No live calls left: show "Call ended" briefly, then close.
    fn show_ended(&self) {
        let imp = self.imp();
        if imp.ended.replace(true) {
            return;
        }
        self.add_css_class("ended");
        let elapsed = imp.last_elapsed_ms.get();
        imp.status.set_text(&if elapsed > 0 {
            // Translators: {time} is how long the call lasted, such as "1:05".
            gettext_f(
                "Call ended · {time}",
                &[("time", &format_call_timer(elapsed))],
            )
        } else {
            gettext("Call ended")
        });
        imp.audio_note.set_text("");
        imp.mute.set_sensitive(false);
        imp.hangup.set_sensitive(false);
        for (_, b) in imp.targets.borrow().iter() {
            b.set_sensitive(false);
        }
        for w in imp.others.borrow_mut().drain(..) {
            imp.others_group.remove(&w);
        }
        imp.others_group.set_visible(false);
        let weak = self.downgrade();
        glib::timeout_add_local_once(Duration::from_millis(1_800), move || {
            if let Some(w) = weak.upgrade() {
                if w.imp().ended.get() {
                    w.close();
                }
            }
        });
    }

    fn current_id(&self) -> Option<String> {
        self.imp().current.borrow().as_ref().map(|c| c.id.clone())
    }

    fn hang_up_current(&self) {
        if let Some(id) = self.current_id() {
            self.end_call(&id, false);
        }
    }

    fn end_call(&self, call_id: &str, reject: bool) {
        let app = TetherApplication::default();
        let backend = app.backend();
        let dev = self.device().id();
        let id = call_id.to_owned();
        glib::spawn_future_local(async move {
            let res = if reject {
                backend.reject_call(&dev, &id).await
            } else {
                backend.hang_up_call(&dev, &id).await
            };
            if let Err(e) = res {
                app.toast(&gettext_f(
                    "Could not end the call: {error}",
                    &[("error", &e)],
                ));
            }
        });
    }

    fn set_muted(&self, muted: bool) {
        let Some(id) = self.current_id() else { return };
        let app = TetherApplication::default();
        let backend = app.backend();
        let dev = self.device().id();
        let w = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.set_call_muted(&dev, &id, muted).await {
                app.toast(&gettext_f(
                    "Could not change mute: {error}",
                    &[("error", &e)],
                ));
                w.refresh();
            }
        });
    }

    fn set_audio(&self, target: AudioTarget) {
        let Some(id) = self.current_id() else { return };
        let app = TetherApplication::default();
        let backend = app.backend();
        let dev = self.device().id();
        let w = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.set_call_audio(&dev, &id, target).await {
                app.toast(&gettext_f(
                    "Could not switch the call audio: {error}",
                    &[("error", &e)],
                ));
                w.refresh();
            }
        });
    }
}

/// A circular control with a caption underneath.
fn labelled(control: &gtk::Widget, label: &gtk::Label) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    control.set_halign(gtk::Align::Center);
    b.append(control);
    label.add_css_class("caption");
    b.append(label);
    b
}
