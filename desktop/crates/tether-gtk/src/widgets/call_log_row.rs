// SPDX-License-Identifier: GPL-3.0-or-later
//! One call-log entry: avatar, name (red when missed), type icon + label,
//! SIM, duration, relative time, and *Message* / *Call back* buttons.

use std::cell::OnceCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::backend::calls::format_call_duration;
use crate::backend::{CallLogEntry, SimInfo};
use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::models::CallLogObject;
use crate::util;
use crate::widgets::avatar;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct CallLogRow {
        pub object: OnceCell<CallLogObject>,
        pub title: gtk::Label,
        pub type_icon: gtk::Image,
        pub detail: gtk::Label,
        pub time: gtk::Label,
        pub message: gtk::Button,
        pub call: gtk::Button,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CallLogRow {
        const NAME: &'static str = "TetherCallLogRow";
        type Type = super::CallLogRow;
        type ParentType = gtk::ListBoxRow;
    }

    impl ObjectImpl for CallLogRow {}
    impl WidgetImpl for CallLogRow {}
    impl ListBoxRowImpl for CallLogRow {}
}

glib::wrapper! {
    pub struct CallLogRow(ObjectSubclass<imp::CallLogRow>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl CallLogRow {
    /// `can_dial` / `can_message` decide which suffix buttons appear.
    pub fn new(obj: &CallLogObject, sims: &[SimInfo], can_dial: bool, can_message: bool) -> Self {
        let row: Self = glib::Object::new();
        row.imp().object.set(obj.clone()).expect("fresh row");
        row.build_ui(&obj.entry(), sims, can_dial, can_message);
        row
    }

    pub fn entry(&self) -> CallLogEntry {
        self.imp()
            .object
            .get()
            .map(|o| o.entry())
            .unwrap_or_default()
    }

    pub fn call_button(&self) -> &gtk::Button {
        &self.imp().call
    }

    pub fn message_button(&self) -> &gtk::Button {
        &self.imp().message
    }

    fn build_ui(&self, e: &CallLogEntry, sims: &[SimInfo], can_dial: bool, can_message: bool) {
        let imp = self.imp();
        self.add_css_class("call-log-row");
        if e.kind.is_missed() {
            self.add_css_class("missed");
        }
        if e.new {
            self.add_css_class("unseen");
        }
        let outer = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        outer.set_margin_top(6);
        outer.set_margin_bottom(6);
        outer.set_margin_start(6);
        outer.set_margin_end(6);

        let title = e.title();
        let av = avatar::make(
            40,
            if e.name.is_empty() { "" } else { &title },
            &e.photo_path,
            false,
        );
        av.set_valign(gtk::Align::Center);
        outer.append(&av);

        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.set_hexpand(true);
        texts.set_valign(gtk::Align::Center);
        imp.title.set_text(&title);
        imp.title.set_xalign(0.0);
        imp.title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.title.add_css_class("call-log-title");
        texts.append(&imp.title);

        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        imp.type_icon.set_icon_name(Some(e.kind.icon_name()));
        imp.type_icon.set_pixel_size(14);
        imp.type_icon.add_css_class("call-type-icon");
        line.append(&imp.type_icon);
        // The number is in the row tooltip (and is the title for unknown callers).
        let mut parts: Vec<String> = vec![e.kind.label().to_owned()];
        let sim = crate::backend::calls::sim_short_label(sims, e.sub_id);
        if !sim.is_empty() {
            parts.push(sim);
        }
        let dur = format_call_duration(e.duration_s);
        if !dur.is_empty() {
            parts.push(dur);
        }
        imp.detail.set_text(&parts.join(" · "));
        imp.detail.set_xalign(0.0);
        imp.detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.detail.add_css_class("dim-label");
        imp.detail.add_css_class("caption");
        imp.detail.set_hexpand(true);
        line.append(&imp.detail);
        texts.append(&line);
        outer.append(&texts);

        imp.time.add_css_class("caption");
        imp.time.add_css_class("dim-label");
        imp.time.add_css_class("numeric");
        imp.time.set_valign(gtk::Align::Center);
        outer.append(&imp.time);

        imp.message.set_icon_name("chat-message-new-symbolic");
        imp.message.add_css_class("flat");
        imp.message.add_css_class("circular");
        imp.message.set_valign(gtk::Align::Center);
        imp.message
            .set_tooltip_text(Some(&gettext("Send a message")));
        imp.message.set_visible(can_message && !e.number.is_empty());
        outer.append(&imp.message);

        imp.call.set_icon_name("call-start-symbolic");
        imp.call.add_css_class("flat");
        imp.call.add_css_class("circular");
        imp.call.add_css_class("call-back-button");
        imp.call.set_valign(gtk::Align::Center);
        // Translators: tooltip of the call-back button in the call log; {name}
        // is a contact name or a phone number.
        imp.call
            .set_tooltip_text(Some(&gettext_f("Call {name}", &[("name", &e.title())])));
        imp.call.set_visible(can_dial && !e.number.is_empty());
        outer.append(&imp.call);

        self.set_child(Some(&outer));
        self.set_tooltip_text(if e.number.is_empty() {
            None
        } else {
            Some(e.number.as_str())
        });
        self.refresh_time();
    }

    /// "Just now" / "12 min ago" within the hour, otherwise the clock time
    /// (rows sit under a day header).
    pub fn refresh_time(&self) {
        let date = self.entry().date_ms;
        let age = util::now_ms().saturating_sub(date);
        let text = if age < 60_000 {
            // Translators: time of a call that ended less than a minute ago.
            gettext("Just now")
        } else if age < 3_600_000 {
            let n = age / 60_000;
            // Translators: time of a call in the call log, {n} minutes ago
            // (1 to 59); keep it short.
            ngettext_f("{n} min ago", "{n} min ago", n, &[("n", &n)])
        } else {
            util::clock_time(date)
        };
        self.imp().time.set_text(&text);
    }
}
