// SPDX-License-Identifier: GPL-3.0-or-later
//! Message composer: multi-line text view, emoji chooser, attach button with
//! removable file chips, SIM selector (when the phone has several SIMs) and a
//! Send button. Enter and Ctrl+Enter send, Shift+Enter inserts a newline.

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use gtk::glib::subclass::Signal;
use gtk::{gdk, gio};
use tracing::warn;

use crate::backend::calls::{sim_choice_label, DEFAULT_SIM};
use crate::backend::SimInfo;
use crate::i18n::gettext;
use crate::util;

/// Called with the `sub_id` the user picked.
type SimChosen = Box<dyn Fn(i32)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Composer {
        pub chips: gtk::Box,
        pub text: gtk::TextView,
        pub attach: gtk::Button,
        pub emoji: gtk::MenuButton,
        pub sim: gtk::DropDown,
        pub send: gtk::Button,
        pub attachments: RefCell<Vec<String>>,
        pub sims: RefCell<Vec<SimInfo>>,
        /// Set while the code moves the SIM selector.
        pub sim_updating: Cell<bool>,
        /// The user picked a SIM for the open thread; defaults no longer move it.
        pub sim_chosen: Cell<bool>,
        pub sim_chosen_cb: RefCell<Option<SimChosen>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Composer {
        const NAME: &'static str = "TetherComposer";
        type Type = super::Composer;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for Composer {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }

        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    // body, attachment paths, sub_id
                    Signal::builder("send")
                        .param_types([
                            String::static_type(),
                            glib::StrV::static_type(),
                            i32::static_type(),
                        ])
                        .build(),
                ]
            })
        }
    }
    impl WidgetImpl for Composer {}
    impl BoxImpl for Composer {}
}

glib::wrapper! {
    pub struct Composer(ObjectSubclass<imp::Composer>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl Default for Composer {
    fn default() -> Self {
        Self::new()
    }
}

impl Composer {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.set_orientation(gtk::Orientation::Vertical);
        self.set_spacing(6);
        self.add_css_class("composer");
        self.set_margin_top(6);
        self.set_margin_bottom(8);
        self.set_margin_start(8);
        self.set_margin_end(8);

        imp.chips.set_orientation(gtk::Orientation::Horizontal);
        imp.chips.set_spacing(6);
        imp.chips.set_visible(false);
        let chips_scroller = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .child(&imp.chips)
            .build();
        chips_scroller.set_visible(false);
        imp.chips
            .bind_property("visible", &chips_scroller, "visible")
            .sync_create()
            .build();
        self.append(&chips_scroller);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.set_valign(gtk::Align::End);

        imp.attach.set_icon_name("mail-attachment-symbolic");
        imp.attach.add_css_class("flat");
        imp.attach.add_css_class("circular");
        imp.attach.set_valign(gtk::Align::End);
        imp.attach
            .set_tooltip_text(Some(&gettext("Attach files (sent as MMS)")));
        let c = self.clone();
        imp.attach.connect_clicked(move |_| c.pick_attachments());
        row.append(&imp.attach);

        imp.emoji.set_icon_name("face-smile-symbolic");
        imp.emoji.add_css_class("flat");
        imp.emoji.add_css_class("circular");
        imp.emoji.set_valign(gtk::Align::End);
        imp.emoji.set_tooltip_text(Some(&gettext("Insert emoji")));
        let chooser = gtk::EmojiChooser::new();
        let text = imp.text.clone();
        chooser.connect_emoji_picked(move |_, emoji| {
            text.buffer().insert_at_cursor(emoji);
            text.grab_focus();
        });
        imp.emoji.set_popover(Some(&chooser));
        row.append(&imp.emoji);

        imp.text.set_wrap_mode(gtk::WrapMode::WordChar);
        imp.text.set_accepts_tab(false);
        imp.text.set_hexpand(true);
        imp.text.set_top_margin(8);
        imp.text.set_bottom_margin(8);
        imp.text.set_left_margin(10);
        imp.text.set_right_margin(10);
        imp.text
            .set_input_hints(gtk::InputHints::SPELLCHECK | gtk::InputHints::EMOJI);
        imp.text.add_css_class("composer-text");
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(150)
            .hexpand(true)
            .child(&imp.text)
            .build();
        scroller.add_css_class("composer-scroller");
        row.append(&scroller);

        // Enter sends; Shift+Enter newline; Ctrl+Enter also sends.
        let key = gtk::EventControllerKey::new();
        let c = self.clone();
        key.connect_key_pressed(move |_, keyval, _, state| {
            if matches!(
                keyval,
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
            ) {
                if state.contains(gdk::ModifierType::SHIFT_MASK) {
                    return glib::Propagation::Proceed;
                }
                c.submit();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        imp.text.add_controller(key);

        imp.sim.set_valign(gtk::Align::End);
        imp.sim.set_visible(false);
        imp.sim
            .set_tooltip_text(Some(&gettext("The SIM that sends the message")));
        // Translators: accessible name of the list of SIM cards beside the
        // message field ("send with this SIM").
        imp.sim
            .update_property(&[gtk::accessible::Property::Label(&gettext("Send with"))]);
        let c = self.clone();
        imp.sim.connect_selected_notify(move |_| {
            let imp = c.imp();
            if imp.sim_updating.get() || !imp.sim.is_visible() {
                return;
            }
            imp.sim_chosen.set(true);
            let sub_id = c.selected_sub_id();
            if let Some(f) = imp.sim_chosen_cb.borrow().as_ref() {
                f(sub_id);
            }
        });
        row.append(&imp.sim);

        imp.send.set_icon_name("document-send-symbolic");
        imp.send.add_css_class("suggested-action");
        imp.send.add_css_class("circular");
        imp.send.set_valign(gtk::Align::End);
        // Translators: tooltip of the send button; Enter is the key that also sends.
        imp.send.set_tooltip_text(Some(&gettext("Send (Enter)")));
        imp.send.set_sensitive(false);
        let c = self.clone();
        imp.send.connect_clicked(move |_| c.submit());
        row.append(&imp.send);
        self.append(&row);

        let c = self.clone();
        imp.text
            .buffer()
            .connect_changed(move |_| c.update_send_state());

        // Drop files onto the composer to attach them.
        let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let c = self.clone();
        target.connect_drop(move |_, value, _, _| {
            let Ok(list) = value.get::<gdk::FileList>() else {
                return false;
            };
            for f in list.files() {
                if let Some(p) = f.path() {
                    c.add_attachment(&p.to_string_lossy());
                }
            }
            true
        });
        self.add_controller(target);
    }

    fn body(&self) -> String {
        let buffer = self.imp().text.buffer();
        let (start, end) = buffer.bounds();
        buffer.text(&start, &end, false).trim().to_owned()
    }

    fn update_send_state(&self) {
        let imp = self.imp();
        let has = !self.body().is_empty() || !imp.attachments.borrow().is_empty();
        imp.send.set_sensitive(has && self.is_sensitive());
    }

    fn submit(&self) {
        let imp = self.imp();
        let body = self.body();
        let attachments = imp.attachments.borrow().clone();
        if body.is_empty() && attachments.is_empty() {
            return;
        }
        let sub_id = self.selected_sub_id();
        let strv = glib::StrV::from(attachments);
        self.emit_by_name::<()>("send", &[&body, &strv, &sub_id]);
    }

    /// `sub_id` of the selected SIM; `DEFAULT_SIM` when the user and the
    /// thread's history chose none (the phone then uses its default).
    pub fn selected_sub_id(&self) -> i32 {
        let imp = self.imp();
        let sims = imp.sims.borrow();
        if sims.len() < 2 || !imp.sim.is_visible() {
            return DEFAULT_SIM;
        }
        // Entry 0 is "Phone's default".
        (imp.sim.selected() as usize)
            .checked_sub(1)
            .and_then(|i| sims.get(i))
            .map_or(DEFAULT_SIM, |s| s.sub_id)
    }

    fn select_sub_id(&self, sub_id: i32) {
        let imp = self.imp();
        let index = imp
            .sims
            .borrow()
            .iter()
            .position(|s| s.sub_id == sub_id)
            .map_or(0, |i| i + 1);
        imp.sim_updating.set(true);
        imp.sim.set_selected(index as u32);
        imp.sim_updating.set(false);
    }

    /// Show the SIM selector when there is a choice. The selection stays on
    /// the same SIM when the list changes.
    pub fn set_sims(&self, sims: &[SimInfo]) {
        let imp = self.imp();
        if *imp.sims.borrow() == sims {
            return;
        }
        let keep = self.selected_sub_id();
        *imp.sims.borrow_mut() = sims.to_vec();
        let show = sims.len() > 1;
        imp.sim_updating.set(true);
        imp.sim.set_visible(show);
        if show {
            // Translators: entry of a SIM list: the phone picks the SIM it uses
            // by default.
            let mut labels = vec![gettext("Phone's default")];
            labels.extend((0..sims.len()).map(|i| sim_choice_label(sims, i)));
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            imp.sim.set_model(Some(&gtk::StringList::new(&refs)));
        }
        imp.sim_updating.set(false);
        if show {
            self.select_sub_id(keep);
        }
    }

    /// Move the selector to `sub_id` (the thread's SIM, or the remembered
    /// one) or, with `None`, to the phone's default, unless the user already
    /// picked a SIM for this thread.
    pub fn prefer_sim(&self, sub_id: Option<i32>) {
        if !self.imp().sim_chosen.get() {
            self.select_sub_id(sub_id.unwrap_or(DEFAULT_SIM));
        }
    }

    /// A new thread is shown: its default SIM applies again.
    pub fn reset_sim_choice(&self) {
        self.imp().sim_chosen.set(false);
    }

    /// `f(sub_id)` runs when the user picks a SIM.
    pub fn connect_sim_chosen<F: Fn(i32) + 'static>(&self, f: F) {
        *self.imp().sim_chosen_cb.borrow_mut() = Some(Box::new(f));
    }

    /// Clear text and attachments after a successful send.
    pub fn clear(&self) {
        let imp = self.imp();
        imp.text.buffer().set_text("");
        imp.attachments.borrow_mut().clear();
        self.rebuild_chips();
        self.update_send_state();
    }

    /// Put the caret in the text view.
    pub fn focus(&self) {
        self.imp().text.grab_focus();
    }

    /// Pre-fill the body (e.g. a retry).
    pub fn set_body(&self, body: &str) {
        self.imp().text.buffer().set_text(body);
    }

    /// Enable/disable everything (device disconnected).
    pub fn set_enabled(&self, enabled: bool) {
        self.set_sensitive(enabled);
        self.update_send_state();
    }

    /// Allow/forbid attachments (`messages.mms` capability).
    pub fn set_mms_allowed(&self, allowed: bool) {
        self.imp().attach.set_visible(allowed);
    }

    pub fn set_placeholder(&self, text: &str) {
        self.imp().text.set_tooltip_text(Some(text));
    }

    fn pick_attachments(&self) {
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Attach files"))
            .modal(true)
            .build();
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(&gettext("Images and videos")));
        filter.add_mime_type("image/*");
        filter.add_mime_type("video/*");
        let all = gtk::FileFilter::new();
        all.set_name(Some(&gettext("All files")));
        all.add_pattern("*");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        filters.append(&all);
        dialog.set_filters(Some(&filters));
        dialog.set_default_filter(Some(&filter));
        let root = self.root().and_downcast::<gtk::Window>();
        let c = self.clone();
        glib::spawn_future_local(async move {
            match dialog.open_multiple_future(root.as_ref()).await {
                Ok(files) => {
                    for i in 0..files.n_items() {
                        if let Some(p) = files
                            .item(i)
                            .and_downcast::<gio::File>()
                            .and_then(|f| f.path())
                        {
                            c.add_attachment(&p.to_string_lossy());
                        }
                    }
                }
                Err(e) => {
                    if !e.matches(gtk::DialogError::Dismissed)
                        && !e.matches(gtk::DialogError::Cancelled)
                    {
                        warn!("attachment dialog: {e}");
                    }
                }
            }
        });
    }

    pub fn add_attachment(&self, path: &str) {
        let imp = self.imp();
        if imp.attachments.borrow().iter().any(|p| p == path) {
            return;
        }
        imp.attachments.borrow_mut().push(path.to_owned());
        self.rebuild_chips();
        self.update_send_state();
    }

    fn rebuild_chips(&self) {
        let imp = self.imp();
        while let Some(child) = imp.chips.first_child() {
            imp.chips.remove(&child);
        }
        let paths = imp.attachments.borrow().clone();
        imp.chips.set_visible(!paths.is_empty());
        for path in paths {
            let chip = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            chip.add_css_class("attachment-chip");
            chip.add_css_class("composer-chip");
            let mime = gio::content_type_guess(Some(std::path::Path::new(&path)), &[]).0;
            let icon = gtk::Image::from_icon_name(util::mime_icon_name(&mime));
            chip.append(&icon);
            let label = gtk::Label::new(Some(&util::file_name(&path)));
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            label.set_max_width_chars(24);
            chip.append(&label);
            let remove = gtk::Button::from_icon_name("window-close-symbolic");
            remove.add_css_class("flat");
            remove.add_css_class("circular");
            remove.set_tooltip_text(Some(&gettext("Remove attachment")));
            let c = self.clone();
            let p = path.clone();
            remove.connect_clicked(move |_| {
                c.imp().attachments.borrow_mut().retain(|x| x != &p);
                c.rebuild_chips();
                c.update_send_state();
            });
            chip.append(&remove);
            imp.chips.append(&chip);
        }
    }

    pub fn connect_send<F: Fn(&Self, &str, &[String], i32) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "send",
            false,
            glib::closure_local!(
                move |c: Self, body: String, atts: glib::StrV, sub_id: i32| {
                    let atts: Vec<String> = atts.iter().map(|s| s.to_string()).collect();
                    f(&c, &body, &atts, sub_id)
                }
            ),
        )
    }
}
