// SPDX-License-Identifier: GPL-3.0-or-later
//! One notification in the device page: icon, app/time, title, text,
//! per-action buttons, inline reply entry, "Open on phone" and dismiss.

use std::cell::OnceCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};
use tracing::debug;

use crate::application::TetherApplication;
use crate::backend::Notification;
use crate::i18n::{gettext, gettext_f};
use crate::models::NotificationObject;
use crate::util;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct NotificationRow {
        pub notification: OnceCell<NotificationObject>,
        pub device_id: OnceCell<String>,
        pub icon: gtk::Image,
        pub app_label: gtk::Label,
        pub time_label: gtk::Label,
        pub title_label: gtk::Label,
        pub text_label: gtk::Label,
        pub dismiss_button: gtk::Button,
        pub actions_box: gtk::Box,
        pub reply_box: gtk::Box,
        pub reply_entry: gtk::Entry,
        pub reply_button: gtk::Button,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for NotificationRow {
        const NAME: &'static str = "TetherNotificationRow";
        type Type = super::NotificationRow;
        type ParentType = gtk::ListBoxRow;
    }

    impl ObjectImpl for NotificationRow {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }
    }
    impl WidgetImpl for NotificationRow {}
    impl ListBoxRowImpl for NotificationRow {}
}

glib::wrapper! {
    pub struct NotificationRow(ObjectSubclass<imp::NotificationRow>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl NotificationRow {
    pub fn new(device_id: &str, notification: &NotificationObject) -> Self {
        let row: Self = glib::Object::new();
        row.imp()
            .device_id
            .set(device_id.to_owned())
            .expect("fresh row");
        row.imp()
            .notification
            .set(notification.clone())
            .expect("fresh row");
        let weak = row.downgrade();
        notification.connect_revision_notify(move |_| {
            if let Some(row) = weak.upgrade() {
                row.refresh();
            }
        });
        row.refresh();
        row
    }

    pub fn key(&self) -> String {
        self.imp()
            .notification
            .get()
            .map(|n| n.key())
            .unwrap_or_default()
    }

    /// The notification this row shows.
    pub fn notification(&self) -> Notification {
        self.data()
    }

    fn data(&self) -> Notification {
        self.imp()
            .notification
            .get()
            .map(|n| n.notification())
            .unwrap_or_default()
    }

    fn device_id(&self) -> String {
        self.imp().device_id.get().cloned().unwrap_or_default()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.set_activatable(false);
        self.set_selectable(false);
        self.add_css_class("notification-row");

        let outer = gtk::Box::new(gtk::Orientation::Vertical, 8);
        outer.set_margin_top(10);
        outer.set_margin_bottom(10);
        outer.set_margin_start(12);
        outer.set_margin_end(8);

        let top = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        imp.icon.set_pixel_size(40);
        imp.icon.set_valign(gtk::Align::Start);
        imp.icon.add_css_class("notification-icon");
        top.append(&imp.icon);

        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.set_hexpand(true);
        let meta = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        imp.app_label.add_css_class("caption");
        imp.app_label.add_css_class("dim-label");
        imp.app_label.set_xalign(0.0);
        imp.app_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.app_label.set_hexpand(true);
        imp.time_label.add_css_class("caption");
        imp.time_label.add_css_class("dim-label");
        imp.time_label.add_css_class("numeric");
        meta.append(&imp.app_label);
        meta.append(&imp.time_label);
        texts.append(&meta);

        imp.title_label.add_css_class("heading");
        imp.title_label.set_xalign(0.0);
        imp.title_label.set_wrap(true);
        imp.title_label
            .set_wrap_mode(gtk::pango::WrapMode::WordChar);
        imp.title_label.set_lines(2);
        imp.title_label
            .set_ellipsize(gtk::pango::EllipsizeMode::End);
        texts.append(&imp.title_label);

        imp.text_label.set_xalign(0.0);
        imp.text_label.set_wrap(true);
        imp.text_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        imp.text_label.set_lines(4);
        imp.text_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.text_label.set_selectable(true);
        imp.text_label.add_css_class("notification-text");
        texts.append(&imp.text_label);
        top.append(&texts);

        imp.dismiss_button.set_icon_name("window-close-symbolic");
        imp.dismiss_button
            .set_tooltip_text(Some(&gettext("Dismiss on phone")));
        imp.dismiss_button.set_valign(gtk::Align::Start);
        imp.dismiss_button.add_css_class("flat");
        imp.dismiss_button.add_css_class("circular");
        let row = self.clone();
        imp.dismiss_button.connect_clicked(move |_| row.dismiss());
        top.append(&imp.dismiss_button);
        outer.append(&top);

        imp.actions_box
            .set_orientation(gtk::Orientation::Horizontal);
        imp.actions_box.set_spacing(6);
        imp.actions_box.set_margin_start(52);
        // Several action buttons must not widen the row: scroll them instead.
        let actions_scroller = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .child(&imp.actions_box)
            .build();
        outer.append(&actions_scroller);

        imp.reply_box.set_orientation(gtk::Orientation::Horizontal);
        imp.reply_box.set_spacing(6);
        imp.reply_box.set_margin_start(52);
        imp.reply_box.add_css_class("linked");
        imp.reply_entry.set_hexpand(true);
        imp.reply_entry
            .set_input_hints(gtk::InputHints::SPELLCHECK | gtk::InputHints::EMOJI);
        imp.reply_button.set_icon_name("document-send-symbolic");
        imp.reply_button
            .set_tooltip_text(Some(&gettext("Send reply")));
        imp.reply_button.add_css_class("suggested-action");
        imp.reply_box.append(&imp.reply_entry);
        imp.reply_box.append(&imp.reply_button);
        let row = self.clone();
        imp.reply_entry.connect_activate(move |_| row.send_reply());
        let row = self.clone();
        imp.reply_button.connect_clicked(move |_| row.send_reply());
        let btn = imp.reply_button.clone();
        imp.reply_entry.connect_changed(move |e| {
            btn.set_sensitive(!e.text().trim().is_empty());
        });
        imp.reply_button.set_sensitive(false);
        outer.append(&imp.reply_box);

        self.set_child(Some(&outer));
    }

    /// Re-render from the model.
    pub fn refresh(&self) {
        let imp = self.imp();
        let n = self.data();

        let app = if n.app_name.is_empty() {
            n.package.clone()
        } else {
            n.app_name.clone()
        };
        let app_text = if n.conversation
            && !n.conversation_title.is_empty()
            && n.conversation_title != n.title
        {
            format!("{app} · {}", n.conversation_title)
        } else {
            app
        };
        imp.app_label.set_text(&app_text);
        self.refresh_time();

        imp.title_label.set_text(&n.title);
        imp.title_label.set_visible(!n.title.is_empty());
        let body = if !n.big_text.is_empty() && n.big_text.len() > n.text.len() {
            n.big_text.clone()
        } else if !n.text.is_empty() {
            n.text.clone()
        } else {
            n.sub_text.clone()
        };
        // For conversations prefer the last message so replies show up.
        let body = match n.messages.last() {
            Some(m) if n.conversation && !m.text.is_empty() => {
                if m.from_self {
                    // Translators: {text} is a message the user sent, shown
                    // in the notification of a conversation.
                    gettext_f("You: {text}", &[("text", &m.text)])
                } else if !m.sender.is_empty() && m.sender != n.title {
                    format!("{}: {}", m.sender, m.text)
                } else {
                    m.text.clone()
                }
            }
            _ => body,
        };
        imp.text_label.set_text(&body);
        imp.text_label.set_visible(!body.is_empty());

        self.load_icon(&n);
        imp.dismiss_button.set_visible(n.clearable);
        imp.dismiss_button.set_sensitive(true);

        // Action buttons.
        while let Some(child) = imp.actions_box.first_child() {
            imp.actions_box.remove(&child);
        }
        for action in n.actions.iter().filter(|a| !a.remote_input) {
            let button = gtk::Button::with_label(&action.title);
            button.add_css_class("pill");
            button.add_css_class("small-pill");
            let row = self.clone();
            let index = action.index;
            button.connect_clicked(move |_| row.activate_action(index as i32, ""));
            imp.actions_box.append(&button);
        }
        let open = gtk::Button::builder()
            .label(gettext("Open on phone"))
            .tooltip_text(gettext("Open this notification on the phone"))
            .build();
        open.add_css_class("pill");
        open.add_css_class("small-pill");
        open.add_css_class("flat");
        let row = self.clone();
        open.connect_clicked(move |_| row.activate_action(-1, ""));
        imp.actions_box.append(&open);

        match n.reply_action() {
            Some(reply) => {
                imp.reply_box.set_visible(true);
                let placeholder = if reply.placeholder.is_empty() {
                    reply.title.clone()
                } else {
                    reply.placeholder.clone()
                };
                imp.reply_entry.set_placeholder_text(Some(&placeholder));
            }
            None => imp.reply_box.set_visible(false),
        }
    }

    /// Update only the relative timestamp (called periodically).
    pub fn refresh_time(&self) {
        let n = self.data();
        self.imp()
            .time_label
            .set_text(&util::relative_time(n.when_ms));
    }

    fn load_icon(&self, n: &Notification) {
        let imp = self.imp();
        let candidates = [n.icon_path.as_str(), n.app_icon_path.as_str()];
        for path in candidates.iter().filter(|p| !p.is_empty()) {
            match gdk::Texture::from_filename(path) {
                Ok(tex) => {
                    imp.icon.set_paintable(Some(&tex));
                    return;
                }
                Err(e) => debug!(path, "cannot load notification icon: {e}"),
            }
        }
        let fallback = if n.conversation {
            "user-available-symbolic"
        } else {
            match n.category.as_str() {
                "email" => "mail-unread-symbolic",
                "call" | "missed_call" => "call-start-symbolic",
                "alarm" => "alarm-symbolic",
                "progress" | "service" => "emblem-synchronizing-symbolic",
                _ => "preferences-system-notifications-symbolic",
            }
        };
        imp.icon.set_icon_name(Some(fallback));
    }

    /// Focus the reply entry (returns false when the notification has no reply action).
    pub fn focus_reply(&self) -> bool {
        let imp = self.imp();
        if !imp.reply_box.is_visible() {
            return false;
        }
        imp.reply_entry.grab_focus();
        true
    }

    fn toast(&self, text: &str) {
        if let Some(win) = self.root().and_downcast::<crate::window::TetherWindow>() {
            win.toast(text);
        }
    }

    fn activate_action(&self, index: i32, text: &str) {
        let backend = TetherApplication::default().backend();
        let device_id = self.device_id();
        let key = self.key();
        let text = text.to_owned();
        let row = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = backend
                .activate_notification(&device_id, &key, index, &text)
                .await
            {
                // Translators: a button of a notification was pressed and
                // the phone could not run it; {error} is the reason.
                row.toast(&gettext_f("Action failed: {error}", &[("error", &e)]));
            }
        });
    }

    fn send_reply(&self) {
        let imp = self.imp();
        let text = imp.reply_entry.text().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let Some(reply) = self.data().reply_action().cloned() else {
            return;
        };
        let backend = TetherApplication::default().backend();
        let device_id = self.device_id();
        let key = self.key();
        let row = self.clone();
        imp.reply_button.set_sensitive(false);
        glib::spawn_future_local(async move {
            let res = backend
                .activate_notification(&device_id, &key, reply.index as i32, &text)
                .await;
            let imp = row.imp();
            match res {
                Ok(()) => {
                    imp.reply_entry.set_text("");
                    row.toast(&gettext("Reply sent"));
                }
                Err(e) => {
                    imp.reply_button.set_sensitive(true);
                    row.toast(&gettext_f("Reply failed: {error}", &[("error", &e)]));
                }
            }
        });
    }

    fn dismiss(&self) {
        let backend = TetherApplication::default().backend();
        let device_id = self.device_id();
        let key = self.key();
        let row = self.clone();
        self.imp().dismiss_button.set_sensitive(false);
        glib::spawn_future_local(async move {
            if let Err(e) = backend.dismiss_notification(&device_id, &key).await {
                row.imp().dismiss_button.set_sensitive(true);
                // Translators: a notification could not be dismissed on
                // the phone; {error} is the reason.
                row.toast(&gettext_f("Dismiss failed: {error}", &[("error", &e)]));
            }
        });
    }
}
