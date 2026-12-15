// SPDX-License-Identifier: GPL-3.0-or-later
//! Conversation rows: a message bubble (left for incoming, right for sent,
//! with sender name in group MMS, image thumbnails, file chips, time and
//! pending/failed state) and a centred day separator. Both expose a sort key
//! so the list box keeps chronological order on insert.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use gtk::glib::subclass::Signal;
use gtk::{gdk, gio};
use tracing::debug;

use crate::backend::{Attachment, Message, MessageType};
use crate::i18n::{gettext, gettext_f};
use crate::util;

/// Longest edge of an inline image thumbnail.
const THUMB_PX: i32 = 260;

/// Chronological position of a row: `(timestamp, rank)`; separators rank
/// before messages of the same instant.
pub fn sort_key(row: &gtk::ListBoxRow) -> (u64, u8, String) {
    if let Some(b) = row.downcast_ref::<MessageBubble>() {
        return (b.date_ms(), 1, b.message_id());
    }
    if let Some(s) = row.downcast_ref::<DaySeparator>() {
        return (s.day_start_ms(), 0, String::new());
    }
    (0, 2, String::new())
}

// ---------------------------------------------------------------------------
// Day separator
// ---------------------------------------------------------------------------

mod sep_imp {
    use super::*;

    #[derive(Default)]
    pub struct DaySeparator {
        pub day_start_ms: Cell<u64>,
        pub label: gtk::Label,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DaySeparator {
        const NAME: &'static str = "TetherDaySeparator";
        type Type = super::DaySeparator;
        type ParentType = gtk::ListBoxRow;
    }

    impl ObjectImpl for DaySeparator {
        fn constructed(&self) {
            self.parent_constructed();
            let row = self.obj();
            row.set_activatable(false);
            row.set_selectable(false);
            row.set_focusable(false);
            row.add_css_class("day-separator-row");
            self.label.add_css_class("day-separator");
            self.label.add_css_class("caption");
            self.label.set_halign(gtk::Align::Center);
            self.label.set_margin_top(10);
            self.label.set_margin_bottom(4);
            row.set_child(Some(&self.label));
        }
    }
    impl WidgetImpl for DaySeparator {}
    impl ListBoxRowImpl for DaySeparator {}
}

glib::wrapper! {
    pub struct DaySeparator(ObjectSubclass<sep_imp::DaySeparator>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl DaySeparator {
    pub fn new(day_start_ms: u64) -> Self {
        let row: Self = glib::Object::new();
        row.imp().day_start_ms.set(day_start_ms);
        row.imp().label.set_text(&util::day_label(day_start_ms));
        row
    }

    pub fn day_start_ms(&self) -> u64 {
        self.imp().day_start_ms.get()
    }

    /// Re-render ("Today" becomes "Yesterday" at midnight).
    pub fn refresh(&self) {
        self.imp()
            .label
            .set_text(&util::day_label(self.day_start_ms()));
    }
}

/// Midnight (local) of the day containing `when_ms`, in Unix ms.
pub fn day_start(when_ms: u64) -> u64 {
    let Ok(dt) = glib::DateTime::from_unix_local((when_ms / 1000) as i64) else {
        return when_ms - when_ms % 86_400_000;
    };
    glib::DateTime::from_local(dt.year(), dt.month(), dt.day_of_month(), 0, 0, 0.0)
        .ok()
        .map(|d| (d.to_unix().max(0) as u64) * 1000)
        .unwrap_or(when_ms - when_ms % 86_400_000)
}

// ---------------------------------------------------------------------------
// Message bubble
// ---------------------------------------------------------------------------

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MessageBubble {
        pub message: RefCell<Message>,
        pub show_sender: Cell<bool>,
        /// The phone's SIMs (for the tooltip).
        pub sims: RefCell<Vec<crate::backend::SimInfo>>,
        pub outer: gtk::Box,
        pub bubble: gtk::Box,
        pub sender: gtk::Label,
        pub subject: gtk::Label,
        pub attachments: gtk::Box,
        pub body: gtk::Label,
        pub footer: gtk::Box,
        pub time: gtk::Label,
        pub state_icon: gtk::Image,
        pub state_label: gtk::Label,
        pub spinner: gtk::Spinner,
        pub retry: gtk::Button,
        /// Attachment widgets by part id (to swap in the real image later).
        pub attachment_widgets: RefCell<HashMap<String, gtk::Widget>>,
        pub device_id: OnceCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageBubble {
        const NAME: &'static str = "TetherMessageBubble";
        type Type = super::MessageBubble;
        type ParentType = gtk::ListBoxRow;
    }

    impl ObjectImpl for MessageBubble {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }

        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    // The user wants to resend a failed message.
                    Signal::builder("retry").build(),
                    // An attachment without a cached path needs `RequestAttachment`.
                    Signal::builder("request-attachment")
                        .param_types([String::static_type()])
                        .build(),
                    // Open an attachment: (part_id, path, mime).
                    Signal::builder("open-attachment")
                        .param_types([
                            String::static_type(),
                            String::static_type(),
                            String::static_type(),
                        ])
                        .build(),
                ]
            })
        }
    }
    impl WidgetImpl for MessageBubble {}
    impl ListBoxRowImpl for MessageBubble {}
}

glib::wrapper! {
    pub struct MessageBubble(ObjectSubclass<imp::MessageBubble>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageBubble {
    /// `show_sender`: group thread, so incoming bubbles carry the sender name.
    pub fn new(message: &Message, show_sender: bool) -> Self {
        let row: Self = glib::Object::new();
        row.imp().show_sender.set(show_sender);
        row.update(message);
        row
    }

    pub fn message(&self) -> Message {
        self.imp().message.borrow().clone()
    }

    /// The phone's SIMs, so that the tooltip can name the one this message
    /// used (only said when the phone has several).
    pub fn set_sims(&self, sims: Vec<crate::backend::SimInfo>) {
        *self.imp().sims.borrow_mut() = sims;
        self.update_tooltip();
    }

    /// Day, time and, on a phone with several SIMs, the SIM.
    fn update_tooltip(&self) {
        let imp = self.imp();
        let m = imp.message.borrow();
        // Translators: tooltip of a message: {day} is the day ("Today",
        // "Yesterday", a date) and {time} the clock time.
        let when = gettext_f(
            "{day} {time}",
            &[
                ("day", &util::day_label(m.date_ms)),
                ("time", &util::clock_time(m.date_ms)),
            ],
        );
        let sim = crate::backend::calls::sim_short_label(&imp.sims.borrow(), m.sub_id);
        self.set_tooltip_text(Some(&if sim.is_empty() {
            when
        } else {
            format!("{when} · {sim}")
        }));
    }

    pub fn message_id(&self) -> String {
        self.imp().message.borrow().id.clone()
    }

    pub fn date_ms(&self) -> u64 {
        self.imp().message.borrow().date_ms
    }

    /// Part ids of attachments shown in this bubble.
    pub fn part_ids(&self) -> Vec<String> {
        self.imp()
            .message
            .borrow()
            .attachments
            .iter()
            .map(|a| a.part_id.clone())
            .collect()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.set_activatable(false);
        self.set_selectable(false);
        self.add_css_class("message-row");

        imp.outer.set_orientation(gtk::Orientation::Horizontal);
        imp.outer.set_margin_top(2);
        imp.outer.set_margin_bottom(2);
        imp.outer.set_margin_start(8);
        imp.outer.set_margin_end(8);

        imp.bubble.set_orientation(gtk::Orientation::Vertical);
        imp.bubble.set_spacing(4);
        imp.bubble.add_css_class("bubble");

        imp.sender.add_css_class("caption-heading");
        imp.sender.add_css_class("bubble-sender");
        imp.sender.set_xalign(0.0);
        imp.sender.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.bubble.append(&imp.sender);

        imp.subject.add_css_class("heading");
        imp.subject.set_xalign(0.0);
        imp.subject.set_wrap(true);
        imp.subject.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        imp.bubble.append(&imp.subject);

        imp.attachments.set_orientation(gtk::Orientation::Vertical);
        imp.attachments.set_spacing(6);
        imp.bubble.append(&imp.attachments);

        imp.body.set_xalign(0.0);
        imp.body.set_wrap(true);
        imp.body.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        imp.body.set_selectable(true);
        imp.body.set_max_width_chars(46);
        imp.body.set_can_focus(false);
        imp.bubble.append(&imp.body);

        imp.footer.set_orientation(gtk::Orientation::Horizontal);
        imp.footer.set_spacing(4);
        imp.footer.set_halign(gtk::Align::End);
        imp.time.add_css_class("caption");
        imp.time.add_css_class("numeric");
        imp.time.add_css_class("bubble-time");
        imp.footer.append(&imp.time);
        imp.spinner.set_size_request(12, 12);
        imp.spinner.set_visible(false);
        imp.footer.append(&imp.spinner);
        imp.state_icon.set_pixel_size(12);
        imp.state_icon.set_visible(false);
        imp.footer.append(&imp.state_icon);
        imp.state_label.add_css_class("caption");
        imp.state_label.set_visible(false);
        imp.footer.append(&imp.state_label);
        // Translators: button under a message that was not sent; sends it again.
        imp.retry.set_label(&gettext("Retry"));
        imp.retry.add_css_class("flat");
        imp.retry.add_css_class("small-pill");
        imp.retry.add_css_class("pill");
        imp.retry.set_visible(false);
        let row = self.clone();
        imp.retry
            .connect_clicked(move |_| row.emit_by_name::<()>("retry", &[]));
        imp.footer.append(&imp.retry);
        imp.bubble.append(&imp.footer);

        imp.outer.append(&imp.bubble);
        self.set_child(Some(&imp.outer));
    }

    /// Re-render from a (possibly updated) message.
    pub fn update(&self, m: &Message) {
        let imp = self.imp();
        let old = imp.message.replace(m.clone());
        let outgoing = m.kind.is_outgoing();

        imp.outer.set_halign(if outgoing {
            gtk::Align::End
        } else {
            gtk::Align::Start
        });
        for c in ["bubble-in", "bubble-out", "bubble-failed", "bubble-pending"] {
            imp.bubble.remove_css_class(c);
        }
        imp.bubble
            .add_css_class(if outgoing { "bubble-out" } else { "bubble-in" });

        let sender = if !outgoing && imp.show_sender.get() {
            if m.sender_name.is_empty() {
                m.addresses.first().cloned().unwrap_or_default()
            } else {
                m.sender_name.clone()
            }
        } else {
            String::new()
        };
        imp.sender.set_text(&sender);
        imp.sender.set_visible(!sender.is_empty());

        imp.subject.set_text(&m.subject);
        imp.subject.set_visible(!m.subject.is_empty());

        imp.body.set_text(&m.body);
        imp.body.set_visible(!m.body.trim().is_empty());

        if old.attachments != m.attachments || imp.attachment_widgets.borrow().is_empty() {
            self.rebuild_attachments(&m.attachments);
        }
        imp.attachments.set_visible(!m.attachments.is_empty());

        imp.time.set_text(&util::clock_time(m.date_ms));
        self.update_tooltip();

        // State.
        let failed = m.kind == MessageType::Failed;
        let pending = m.pending || matches!(m.kind, MessageType::Outbox | MessageType::Queued);
        imp.spinner.set_visible(pending && !failed);
        imp.spinner.set_spinning(pending && !failed);
        imp.retry.set_visible(failed);
        imp.state_icon.set_visible(failed || (outgoing && !pending));
        imp.state_label.set_visible(failed || pending);
        if failed {
            imp.bubble.add_css_class("bubble-failed");
            imp.state_icon
                .set_icon_name(Some("dialog-warning-symbolic"));
            imp.state_label.set_text(&gettext("Not sent"));
        } else if pending {
            imp.bubble.add_css_class("bubble-pending");
            imp.state_label.set_text(&gettext("Sending…"));
        } else if outgoing {
            imp.state_icon.set_icon_name(Some("emblem-ok-symbolic"));
        }
    }

    /// Mark a provisional bubble as failed (from `MessageSendResult`).
    pub fn set_failed(&self, error: &str) {
        let mut m = self.message();
        m.kind = MessageType::Failed;
        m.pending = false;
        self.update(&m);
        if !error.is_empty() {
            // Translators: under a message that was not sent; {error} is the
            // reason the phone gave.
            self.imp()
                .state_label
                .set_text(&gettext_f("Not sent · {error}", &[("error", &error)]));
        }
    }

    fn rebuild_attachments(&self, attachments: &[Attachment]) {
        let imp = self.imp();
        while let Some(child) = imp.attachments.first_child() {
            imp.attachments.remove(&child);
        }
        imp.attachment_widgets.borrow_mut().clear();
        for a in attachments {
            let widget: gtk::Widget = if a.is_image() {
                self.image_widget(a).upcast()
            } else {
                self.chip_widget(a).upcast()
            };
            imp.attachments.append(&widget);
            imp.attachment_widgets
                .borrow_mut()
                .insert(a.part_id.clone(), widget);
            if a.path.is_empty() {
                self.emit_by_name::<()>("request-attachment", &[&a.part_id]);
            }
        }
    }

    fn image_widget(&self, a: &Attachment) -> gtk::Button {
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.add_css_class("attachment-image");
        button.set_tooltip_text(Some(&if a.name.is_empty() {
            gettext("Open image")
        } else {
            // Translators: tooltip of a picture in a message; {name} is its
            // file name.
            gettext_f("Open {name}", &[("name", &a.name)])
        }));
        let (w, h) = thumb_size(a.width, a.height);
        let stack = gtk::Stack::new();
        stack.set_size_request(w, h);
        let spinner = gtk::Spinner::builder()
            .spinning(true)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        let placeholder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        placeholder.add_css_class("attachment-placeholder");
        placeholder.append(&spinner);
        placeholder.set_size_request(w, h);
        stack.add_named(&placeholder, Some("loading"));
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::Cover);
        picture.set_can_shrink(true);
        picture.set_size_request(w, h);
        picture.add_css_class("attachment-picture");
        stack.add_named(&picture, Some("image"));
        let broken = gtk::Image::from_icon_name("image-missing-symbolic");
        broken.set_pixel_size(32);
        broken.add_css_class("dim-label");
        stack.add_named(&broken, Some("broken"));
        button.set_child(Some(&stack));
        if !a.path.is_empty() {
            load_picture(&stack, &picture, &a.path);
        }
        let row = self.clone();
        let part_id = a.part_id.clone();
        let mime = a.mime.clone();
        button.connect_clicked(move |_| {
            let path = row
                .message()
                .attachments
                .iter()
                .find(|x| x.part_id == part_id)
                .map(|x| x.path.clone())
                .unwrap_or_default();
            row.emit_by_name::<()>("open-attachment", &[&part_id, &path, &mime]);
        });
        button
    }

    fn chip_widget(&self, a: &Attachment) -> gtk::Button {
        let button = gtk::Button::new();
        button.add_css_class("attachment-chip");
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let icon = gtk::Image::from_icon_name(util::mime_icon_name(&a.mime));
        icon.set_pixel_size(24);
        content.append(&icon);
        let texts = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let name = gtk::Label::new(Some(&if a.name.is_empty() {
            // Translators: shown for a file in a message that has no name.
            gettext("Attachment")
        } else {
            a.name.clone()
        }));
        name.set_xalign(0.0);
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        name.set_max_width_chars(28);
        texts.append(&name);
        let meta = gtk::Label::new(Some(&format!(
            "{}{}",
            util::format_size(a.size),
            if a.mime.is_empty() {
                String::new()
            } else {
                format!(" · {}", a.mime)
            }
        )));
        meta.add_css_class("caption");
        meta.add_css_class("dim-label");
        meta.set_xalign(0.0);
        texts.append(&meta);
        content.append(&texts);
        button.set_child(Some(&content));
        button.set_tooltip_text(Some(&gettext("Open with the default application")));
        let row = self.clone();
        let part_id = a.part_id.clone();
        let mime = a.mime.clone();
        button.connect_clicked(move |_| {
            let path = row
                .message()
                .attachments
                .iter()
                .find(|x| x.part_id == part_id)
                .map(|x| x.path.clone())
                .unwrap_or_default();
            row.emit_by_name::<()>("open-attachment", &[&part_id, &path, &mime]);
        });
        button
    }

    /// `AttachmentReady`: remember the path and show the image.
    pub fn set_attachment_path(&self, part_id: &str, path: &str) {
        let imp = self.imp();
        {
            let mut m = imp.message.borrow_mut();
            for a in m.attachments.iter_mut().filter(|a| a.part_id == part_id) {
                a.path = path.to_owned();
            }
        }
        let widget = imp.attachment_widgets.borrow().get(part_id).cloned();
        let Some(widget) = widget else { return };
        let Some(button) = widget.downcast_ref::<gtk::Button>() else {
            return;
        };
        let Some(stack) = button.child().and_downcast::<gtk::Stack>() else {
            return; // a file chip: nothing to swap
        };
        if path.is_empty() {
            stack.set_visible_child_name("broken");
            return;
        }
        if let Some(picture) = stack.child_by_name("image").and_downcast::<gtk::Picture>() {
            load_picture(&stack, &picture, path);
        }
    }

    pub fn connect_retry<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "retry",
            false,
            glib::closure_local!(move |row: Self| f(&row)),
        )
    }

    pub fn connect_request_attachment<F: Fn(&Self, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "request-attachment",
            false,
            glib::closure_local!(move |row: Self, part_id: String| f(&row, &part_id)),
        )
    }

    pub fn connect_open_attachment<F: Fn(&Self, &str, &str, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "open-attachment",
            false,
            glib::closure_local!(
                move |row: Self, part_id: String, path: String, mime: String| f(
                    &row, &part_id, &path, &mime
                )
            ),
        )
    }
}

/// Fit `(w, h)` into the thumbnail box, defaulting to 4:3 when unknown.
fn thumb_size(w: u32, h: u32) -> (i32, i32) {
    let (w, h) = if w == 0 || h == 0 { (4, 3) } else { (w, h) };
    if w >= h {
        (
            THUMB_PX,
            (THUMB_PX as u64 * h as u64 / w as u64).max(60) as i32,
        )
    } else {
        (
            (THUMB_PX as u64 * w as u64 / h as u64).max(60) as i32,
            THUMB_PX,
        )
    }
}

/// Decode `path` off the main thread and show it in `picture`.
fn load_picture(stack: &gtk::Stack, picture: &gtk::Picture, path: &str) {
    let path_owned = path.to_owned();
    let stack = stack.clone();
    let picture = picture.clone();
    glib::spawn_future_local(async move {
        let p = path_owned.clone();
        let result = gio::spawn_blocking(move || gdk::Texture::from_filename(&p)).await;
        match result {
            Ok(Ok(texture)) => {
                picture.set_paintable(Some(&texture));
                stack.set_visible_child_name("image");
            }
            Ok(Err(e)) => {
                debug!(path = path_owned, "cannot load attachment: {e}");
                stack.set_visible_child_name("broken");
            }
            Err(_) => stack.set_visible_child_name("broken"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::thumb_size;

    #[test]
    fn thumbnails_keep_aspect() {
        assert_eq!(thumb_size(0, 0), (260, 195));
        assert_eq!(thumb_size(1000, 500), (260, 130));
        assert_eq!(thumb_size(500, 1000), (130, 260));
        // Very wide images never collapse below a usable height.
        assert_eq!(thumb_size(5000, 100), (260, 60));
    }
}
