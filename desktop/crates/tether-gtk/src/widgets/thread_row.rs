// SPDX-License-Identifier: GPL-3.0-or-later
//! One thread in the Messages sidebar: avatar, name, snippet, time, unread badge.

use std::cell::OnceCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::i18n::gettext;
use crate::models::ConversationObject;
use crate::util;
use crate::widgets::avatar;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ThreadRow {
        pub conversation: OnceCell<ConversationObject>,
        pub avatar: OnceCell<adw::Avatar>,
        pub title: gtk::Label,
        pub snippet: gtk::Label,
        pub time: gtk::Label,
        pub badge: gtk::Label,
        pub handler: std::cell::RefCell<Option<glib::SignalHandlerId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ThreadRow {
        const NAME: &'static str = "TetherThreadRow";
        type Type = super::ThreadRow;
        type ParentType = gtk::ListBoxRow;
    }

    impl ObjectImpl for ThreadRow {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }

        fn dispose(&self) {
            if let (Some(conv), Some(id)) = (self.conversation.get(), self.handler.take()) {
                conv.disconnect(id);
            }
        }
    }
    impl WidgetImpl for ThreadRow {}
    impl ListBoxRowImpl for ThreadRow {}
}

glib::wrapper! {
    pub struct ThreadRow(ObjectSubclass<imp::ThreadRow>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl ThreadRow {
    pub fn new(conversation: &ConversationObject) -> Self {
        let row: Self = glib::Object::new();
        row.imp()
            .conversation
            .set(conversation.clone())
            .expect("fresh row");
        let weak = row.downgrade();
        let id = conversation.connect_revision_notify(move |_| {
            if let Some(r) = weak.upgrade() {
                r.refresh();
            }
        });
        *row.imp().handler.borrow_mut() = Some(id);
        row.refresh();
        row
    }

    pub fn thread_id(&self) -> String {
        self.imp()
            .conversation
            .get()
            .map(|c| c.thread_id())
            .unwrap_or_default()
    }

    pub fn conversation(&self) -> Option<ConversationObject> {
        self.imp().conversation.get().cloned()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.add_css_class("thread-row");
        let outer = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        outer.set_margin_top(8);
        outer.set_margin_bottom(8);
        outer.set_margin_start(6);
        outer.set_margin_end(6);

        let avatar = adw::Avatar::new(40, None, true);
        avatar.set_valign(gtk::Align::Center);
        outer.append(&avatar);
        imp.avatar.set(avatar).expect("fresh row");

        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.set_hexpand(true);
        texts.set_valign(gtk::Align::Center);
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        imp.title.set_xalign(0.0);
        imp.title.set_hexpand(true);
        imp.title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.title.add_css_class("thread-title");
        top.append(&imp.title);
        imp.time.add_css_class("caption");
        imp.time.add_css_class("dim-label");
        imp.time.add_css_class("numeric");
        imp.time.set_valign(gtk::Align::Start);
        top.append(&imp.time);
        texts.append(&top);

        let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        imp.snippet.set_xalign(0.0);
        imp.snippet.set_hexpand(true);
        imp.snippet.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.snippet.add_css_class("dim-label");
        imp.snippet.add_css_class("thread-snippet");
        imp.snippet.set_single_line_mode(true);
        bottom.append(&imp.snippet);
        imp.badge.add_css_class("unread-badge");
        imp.badge.set_valign(gtk::Align::Center);
        bottom.append(&imp.badge);
        texts.append(&bottom);
        outer.append(&texts);
        self.set_child(Some(&outer));
    }

    fn refresh(&self) {
        let imp = self.imp();
        let Some(conv) = imp.conversation.get() else {
            return;
        };
        let c = conv.conversation();
        let title = c.title();
        imp.title.set_text(&title);
        imp.snippet.set_text(&if c.snippet.is_empty() {
            if c.message_count == 0 {
                gettext("No messages yet")
            } else {
                "…".to_owned()
            }
        } else {
            c.snippet.clone()
        });
        imp.time.set_text(&util::thread_time(c.date_ms));
        let unread = c.unread_count;
        imp.badge.set_visible(unread > 0);
        imp.badge.set_text(&if unread > 99 {
            "99+".to_owned()
        } else {
            unread.to_string()
        });
        if unread > 0 {
            self.add_css_class("unread");
        } else {
            self.remove_css_class("unread");
        }
        if let Some(av) = imp.avatar.get() {
            avatar::update(av, &title, &c.photo_path, c.is_group());
        }
        self.set_tooltip_text(Some(&c.addresses.join(", ")));
    }
}
