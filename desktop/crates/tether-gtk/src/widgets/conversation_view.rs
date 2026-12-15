// SPDX-License-Identifier: GPL-3.0-or-later
//! One conversation: header (avatar, name, participants), the bubble list with
//! day separators and infinite scroll upwards (`GetMessages` with `before_ms`),
//! the ADR-0011 footnote, and the composer. Also hosts the "New message" flow
//! with a recipient entry that autocompletes from `GetContacts`.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::gio;
use gtk::glib;
use gtk::glib::subclass::Signal;
use tracing::{debug, warn};

use crate::application::TetherApplication;
use crate::backend::calls::{reply_sim, sim_for_thread};
use crate::backend::{Attachment, Contact, Message, MessageType};
use crate::dialogs::{image_viewer, ImageViewer};
use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::models::{ConversationObject, DeviceObject};
use crate::util;
use crate::widgets::message_bubble::{day_start, sort_key};
use crate::widgets::{avatar, Composer, DaySeparator, MessageBubble};

/// Messages per `GetMessages` page.
const PAGE: u32 = 50;
/// Distance from the top (px) at which older messages are fetched.
const LOAD_MORE_THRESHOLD: f64 = 200.0;

/// A chosen recipient in the new-message flow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipient {
    name: String,
    address: String,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ConversationView {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub conversation: RefCell<Option<ConversationObject>>,
        pub compose_mode: Cell<bool>,
        pub recipients: RefCell<Vec<Recipient>>,

        pub header_title: adw::WindowTitle,
        pub header_avatar: OnceCell<adw::Avatar>,
        pub recipient_bar: gtk::Box,
        pub recipient_chips: gtk::Box,
        pub recipient_entry: gtk::Entry,
        pub suggestions: gtk::Popover,
        pub suggestions_list: gtk::ListBox,
        pub content_stack: gtk::Stack,
        pub scroller: gtk::ScrolledWindow,
        pub list: gtk::ListBox,
        pub top_spinner: gtk::Spinner,
        pub footnote: gtk::Label,
        pub composer: Composer,

        pub bubbles: RefCell<HashMap<String, MessageBubble>>,
        pub separators: RefCell<HashMap<u64, (DaySeparator, usize)>>,
        pub part_index: RefCell<HashMap<String, String>>,
        pub pending: RefCell<HashMap<String, MessageBubble>>,
        pub has_more: Cell<bool>,
        pub loading: Cell<bool>,
        pub generation: Cell<u32>,
        pub stick_bottom: Cell<bool>,
        pub scroll_fix: Cell<Option<(f64, f64)>>,
        pub contacts: RefCell<Option<Vec<Contact>>>,
        pub contacts_loading: Cell<bool>,
        /// SIM of the open thread's newest message, once known.
        pub thread_sim: Cell<Option<i32>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ConversationView {
        const NAME: &'static str = "TetherConversationView";
        type Type = super::ConversationView;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for ConversationView {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }

        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![Signal::builder("thread-opened")
                    .param_types([String::static_type()])
                    .build()]
            })
        }

        fn dispose(&self) {
            if let Some(dev) = self.device.get() {
                for id in self.handlers.borrow_mut().drain(..) {
                    dev.disconnect(id);
                }
            }
            self.suggestions.unparent();
        }
    }
    impl WidgetImpl for ConversationView {}
    impl BinImpl for ConversationView {}
}

glib::wrapper! {
    pub struct ConversationView(ObjectSubclass<imp::ConversationView>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ConversationView {
    pub fn new(device: &DeviceObject) -> Self {
        let view: Self = glib::Object::new();
        view.imp().device.set(device.clone()).expect("fresh view");
        view.bind_device(device);
        view
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    /// The open thread id (none in new-message mode).
    pub fn thread_id(&self) -> Option<String> {
        self.imp()
            .conversation
            .borrow()
            .as_ref()
            .map(|c| c.thread_id())
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let toolbar = adw::ToolbarView::new();

        // --- Header --------------------------------------------------------
        let header = adw::HeaderBar::new();
        // Nested inside the device page header: no second set of window buttons.
        header.set_show_start_title_buttons(false);
        header.set_show_end_title_buttons(false);
        header.set_title_widget(Some(&imp.header_title));
        let av = adw::Avatar::new(28, None, true);
        header.pack_start(&av);
        imp.header_avatar.set(av).expect("fresh view");
        toolbar.add_top_bar(&header);

        // --- Recipient bar (new message) -----------------------------------
        imp.recipient_bar
            .set_orientation(gtk::Orientation::Horizontal);
        imp.recipient_bar.set_spacing(6);
        imp.recipient_bar.add_css_class("recipient-bar");
        imp.recipient_bar.set_margin_start(12);
        imp.recipient_bar.set_margin_end(12);
        imp.recipient_bar.set_margin_top(6);
        imp.recipient_bar.set_margin_bottom(6);
        // Translators: label before the recipients of a new message.
        let to = gtk::Label::new(Some(&gettext("To:")));
        to.add_css_class("dim-label");
        to.set_valign(gtk::Align::Center);
        imp.recipient_bar.append(&to);
        imp.recipient_chips
            .set_orientation(gtk::Orientation::Horizontal);
        imp.recipient_chips.set_spacing(4);
        imp.recipient_chips.set_valign(gtk::Align::Center);
        let chips_scroller = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .propagate_natural_width(true)
            .max_content_width(420)
            .child(&imp.recipient_chips)
            .build();
        imp.recipient_bar.append(&chips_scroller);
        imp.recipient_entry.set_hexpand(true);
        imp.recipient_entry.set_placeholder_text(Some(&gettext(
            "Name or number — add several for a group MMS",
        )));
        imp.recipient_entry.add_css_class("flat");
        imp.recipient_entry
            .set_input_purpose(gtk::InputPurpose::FreeForm);
        imp.recipient_bar.append(&imp.recipient_entry);
        imp.recipient_bar.set_visible(false);
        toolbar.add_top_bar(&imp.recipient_bar);

        imp.suggestions.set_parent(&imp.recipient_entry);
        imp.suggestions.set_autohide(false);
        imp.suggestions.set_has_arrow(false);
        imp.suggestions.set_position(gtk::PositionType::Bottom);
        imp.suggestions.add_css_class("menu");
        imp.suggestions_list
            .set_selection_mode(gtk::SelectionMode::None);
        imp.suggestions_list.add_css_class("suggestions");
        imp.suggestions_list.set_size_request(340, -1);
        let sug_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(320)
            .min_content_width(320)
            .child(&imp.suggestions_list)
            .build();
        imp.suggestions.set_child(Some(&sug_scroller));
        let view = self.clone();
        imp.suggestions_list.connect_row_activated(move |_, row| {
            if let (Some(name), Some(address)) = (
                row.widget_name()
                    .split_once('\u{1f}')
                    .map(|(n, _)| n.to_owned()),
                row.widget_name()
                    .split_once('\u{1f}')
                    .map(|(_, a)| a.to_owned()),
            ) {
                view.add_recipient(Recipient { name, address });
            }
        });
        let view = self.clone();
        imp.recipient_entry
            .connect_changed(move |_| view.update_suggestions());
        let view = self.clone();
        imp.recipient_entry.connect_activate(move |e| {
            let text = e.text().trim().to_owned();
            if text.is_empty() {
                view.imp().composer.focus();
                return;
            }
            // First suggestion wins; otherwise take the raw text as an address.
            if let Some(row) = view.imp().suggestions_list.row_at_index(0) {
                if view.imp().suggestions.is_visible() {
                    row.activate();
                    return;
                }
            }
            view.add_recipient(Recipient {
                name: String::new(),
                address: text,
            });
        });
        let view = self.clone();
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(move |_| {
            // Give a click on a suggestion a chance to land first.
            let v = view.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
                if !v.imp().recipient_entry.has_focus() {
                    v.imp().suggestions.popdown();
                }
            });
        });
        imp.recipient_entry.add_controller(focus);

        // --- Message list --------------------------------------------------
        imp.list.set_selection_mode(gtk::SelectionMode::None);
        imp.list.add_css_class("message-list");
        imp.list.set_valign(gtk::Align::End);
        imp.list.set_vexpand(true);
        imp.list
            .set_sort_func(|a, b| sort_key(a).cmp(&sort_key(b)).into());
        let list_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        imp.top_spinner.set_visible(false);
        imp.top_spinner.set_margin_top(8);
        imp.top_spinner.set_margin_bottom(8);
        imp.top_spinner.set_halign(gtk::Align::Center);
        list_box.append(&imp.top_spinner);
        list_box.append(&imp.list);
        let clamp = adw::Clamp::builder()
            .maximum_size(900)
            .tightening_threshold(700)
            .child(&list_box)
            .build();
        clamp.set_vexpand(true);
        imp.scroller.set_child(Some(&clamp));
        imp.scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        imp.scroller.set_vexpand(true);
        imp.scroller.add_css_class("conversation-scroller");

        let empty = adw::StatusPage::builder()
            .icon_name("chat-message-new-symbolic")
            .title(gettext("New message"))
            .description(gettext(
                "Add one or more recipients above, then write your message below.",
            ))
            .build();
        empty.add_css_class("compact");
        imp.content_stack.add_named(&imp.scroller, Some("messages"));
        imp.content_stack.add_named(&empty, Some("new"));
        imp.content_stack.set_vexpand(true);
        toolbar.set_content(Some(&imp.content_stack));

        // --- Footnote + composer --------------------------------------------
        let bottom = gtk::Box::new(gtk::Orientation::Vertical, 0);
        imp.footnote
            .set_text(&gettext("Read status is not synced to the phone"));
        imp.footnote.add_css_class("caption");
        imp.footnote.add_css_class("dim-label");
        imp.footnote.set_margin_top(4);
        imp.footnote.set_tooltip_text(Some(&gettext(
            "Tether is not the default SMS app on the phone, so marking threads as read here does not change the phone (ADR-0011).",
        )));
        bottom.append(&imp.footnote);
        bottom.append(&imp.composer);
        toolbar.add_bottom_bar(&bottom);
        toolbar.set_bottom_bar_style(adw::ToolbarStyle::Raised);

        self.set_child(Some(&toolbar));

        // --- Scrolling behaviour ---------------------------------------------
        let adj = imp.scroller.vadjustment();
        let view = self.clone();
        adj.connect_value_changed(move |adj| {
            let imp = view.imp();
            let at_bottom = adj.value() + adj.page_size() >= adj.upper() - 40.0;
            imp.stick_bottom.set(at_bottom);
            if adj.value() < LOAD_MORE_THRESHOLD
                && imp.has_more.get()
                && !imp.loading.get()
                && adj.upper() > adj.page_size()
            {
                view.load_older();
            }
        });
        let view = self.clone();
        adj.connect_changed(move |adj| {
            let imp = view.imp();
            if let Some((old_upper, old_value)) = imp.scroll_fix.take() {
                let delta = adj.upper() - old_upper;
                if delta > 0.0 {
                    adj.set_value(old_value + delta);
                    return;
                }
                imp.scroll_fix.set(Some((old_upper, old_value)));
                return;
            }
            if imp.stick_bottom.get() {
                adj.set_value((adj.upper() - adj.page_size()).max(0.0));
            }
        });

        let view = self.clone();
        imp.composer
            .connect_send(move |_, body, atts, sub_id| view.send(body, atts, sub_id));
        // The SIM the user picks is the default for new messages on this phone.
        let weak = self.downgrade();
        imp.composer.connect_sim_chosen(move |sub_id| {
            if let Some(view) = weak.upgrade() {
                let id = view.device().id();
                TetherApplication::default().update_config(|c| {
                    // Picking the phone's default forgets the remembered SIM.
                    if sub_id < 0 {
                        c.message_sim.remove(&id);
                    } else {
                        c.message_sim.insert(id, sub_id);
                    }
                });
            }
        });

        // Day labels roll over at midnight.
        let weak = self.downgrade();
        glib::timeout_add_local(std::time::Duration::from_secs(60), move || {
            let Some(view) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            for (sep, _) in view.imp().separators.borrow().values() {
                sep.refresh();
            }
            glib::ControlFlow::Continue
        });
    }

    fn bind_device(&self, device: &DeviceObject) {
        let imp = self.imp();
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_message_added(move |_, m| {
                if let Some(v) = weak.upgrade() {
                    v.on_message_added(m);
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_message_removed(move |_, id| {
                if let Some(v) = weak.upgrade() {
                    v.remove_message(id);
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_send_result(move |_, rid, ok, err, mid| {
                if let Some(v) = weak.upgrade() {
                    v.on_send_result(rid, ok, err, mid);
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_attachment_ready(move |_, part, path| {
                if let Some(v) = weak.upgrade() {
                    v.on_attachment_ready(part, path);
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_notify_local(None, move |_, pspec| {
                if let Some(v) = weak.upgrade() {
                    if matches!(pspec.name(), "connected" | "status-line") {
                        v.refresh_composer_state();
                    }
                }
            }));
        // A re-read thread list may name another SIM for replies.
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_conversations_changed(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.apply_default_sim();
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_contacts_changed(move |_| {
                if let Some(v) = weak.upgrade() {
                    *v.imp().contacts.borrow_mut() = None;
                }
            }));
        self.refresh_composer_state();
    }

    fn refresh_composer_state(&self) {
        let imp = self.imp();
        let dev = self.device();
        let snap = dev.snapshot();
        let connected = snap.connected;
        imp.composer.set_enabled(connected);
        imp.composer.set_sims(&snap.sims);
        self.apply_default_sim();
        imp.composer
            .set_mms_allowed(snap.has_capability("messages.mms"));
        imp.composer.set_placeholder(&if connected {
            gettext("Write a message")
        } else {
            gettext("The phone is not connected; messages can be sent once it is back")
        });
    }

    // ---------------------------------------------------------------------
    // Thread handling
    // ---------------------------------------------------------------------

    /// Put the SIM selector on the SIM the daemon names for a reply in this
    /// thread, else on the SIM of the thread's newest message, else
    /// on the one last chosen for this phone, else on the phone's default.
    /// A SIM the user picked for the open thread stays.
    fn apply_default_sim(&self) {
        let imp = self.imp();
        let snap = self.device().snapshot();
        let remembered = TetherApplication::default()
            .config()
            .message_sim
            .get(&snap.id)
            .copied();
        // What the daemon says a reply in this thread uses comes first.
        let conversation = imp
            .conversation
            .borrow()
            .as_ref()
            .and_then(|c| c.conversation().reply_sim);
        imp.composer.prefer_sim(reply_sim(
            &snap.sims,
            conversation,
            imp.thread_sim.get(),
            remembered,
        ));
    }

    fn reset_list(&self) {
        let imp = self.imp();
        imp.thread_sim.set(None);
        imp.composer.reset_sim_choice();
        self.apply_default_sim();
        imp.list.remove_all();
        imp.bubbles.borrow_mut().clear();
        imp.separators.borrow_mut().clear();
        imp.part_index.borrow_mut().clear();
        imp.pending.borrow_mut().clear();
        imp.has_more.set(false);
        imp.loading.set(false);
        imp.scroll_fix.set(None);
        imp.stick_bottom.set(true);
        imp.top_spinner.set_visible(false);
        imp.generation.set(imp.generation.get().wrapping_add(1));
    }

    /// Show an existing thread.
    pub fn set_thread(&self, conv: &ConversationObject) {
        let imp = self.imp();
        if imp.conversation.borrow().as_ref() == Some(conv) && !imp.compose_mode.get() {
            self.maybe_mark_read();
            return;
        }
        self.reset_list();
        imp.compose_mode.set(false);
        imp.recipient_bar.set_visible(false);
        imp.suggestions.popdown();
        imp.recipients.borrow_mut().clear();
        *imp.conversation.borrow_mut() = Some(conv.clone());
        self.apply_default_sim();
        imp.content_stack.set_visible_child_name("messages");
        imp.footnote.set_visible(true);
        self.refresh_header();
        self.load_first_page();
        self.maybe_mark_read();
    }

    /// Start a new message (recipient entry visible).
    pub fn start_new(&self) {
        let imp = self.imp();
        self.reset_list();
        imp.compose_mode.set(true);
        *imp.conversation.borrow_mut() = None;
        self.apply_default_sim();
        imp.recipients.borrow_mut().clear();
        self.rebuild_recipient_chips();
        imp.recipient_entry.set_text("");
        imp.recipient_bar.set_visible(true);
        imp.content_stack.set_visible_child_name("new");
        imp.footnote.set_visible(false);
        self.refresh_header();
        self.ensure_contacts();
        imp.recipient_entry.grab_focus();
    }

    fn refresh_header(&self) {
        let imp = self.imp();
        let av = imp.header_avatar.get().expect("built");
        if imp.compose_mode.get() {
            imp.header_title.set_title(&gettext("New message"));
            let n = imp.recipients.borrow().len();
            // Translators: the number of people a new message goes to.
            let count = ngettext_f("{n} recipient", "{n} recipients", n as u64, &[("n", &n)]);
            imp.header_title.set_subtitle(&match n {
                0 => String::new(),
                1 => count,
                // Translators: shown after the number of recipients when a new
                // message goes to several people ("3 recipients · group MMS").
                _ => [count, gettext("group MMS")].join(" · "),
            });
            av.set_visible(false);
            return;
        }
        let Some(conv) = imp.conversation.borrow().clone() else {
            return;
        };
        let c = conv.conversation();
        imp.header_title.set_title(&c.title());
        let subtitle = if c.is_group() {
            let n = c.addresses.len();
            [
                // Translators: the number of people in a group conversation;
                // their numbers follow.
                ngettext_f(
                    "{n} participant",
                    "{n} participants",
                    n as u64,
                    &[("n", &n)],
                ),
                c.addresses.join(", "),
            ]
            .join(" · ")
        } else if c.display_name.is_empty() {
            String::new()
        } else {
            c.addresses.join(", ")
        };
        imp.header_title.set_subtitle(&subtitle);
        av.set_visible(true);
        avatar::update(av, &c.title(), &c.photo_path, c.is_group());
    }

    fn load_first_page(&self) {
        let imp = self.imp();
        let Some(thread_id) = self.thread_id() else {
            return;
        };
        let gen = imp.generation.get();
        imp.loading.set(true);
        imp.top_spinner.set_visible(true);
        imp.top_spinner.set_spinning(true);
        let backend = TetherApplication::default().backend();
        let dev_id = self.device().id();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let result = backend.get_messages(&dev_id, &thread_id, 0, PAGE).await;
            let imp = view.imp();
            if imp.generation.get() != gen {
                return;
            }
            imp.loading.set(false);
            imp.top_spinner.set_spinning(false);
            imp.top_spinner.set_visible(false);
            match result {
                Ok(messages) => {
                    imp.has_more.set(messages.len() as u32 >= PAGE);
                    imp.stick_bottom.set(true);
                    for m in &messages {
                        view.insert_message(m);
                    }
                    let sims = view.device().snapshot().sims;
                    imp.thread_sim.set(sim_for_thread(&messages, &sims));
                    view.apply_default_sim();
                    view.scroll_to_bottom();
                    view.scroll_to_bottom_soon();
                    view.maybe_mark_read();
                }
                Err(e) => TetherApplication::default().toast(&gettext_f(
                    "Could not load messages: {error}",
                    &[("error", &e)],
                )),
            }
        });
    }

    fn load_older(&self) {
        let imp = self.imp();
        let Some(thread_id) = self.thread_id() else {
            return;
        };
        let oldest = imp
            .bubbles
            .borrow()
            .values()
            .filter(|b| !b.message_id().starts_with("pending:"))
            .map(|b| b.date_ms())
            .min()
            .unwrap_or(0);
        if oldest == 0 {
            imp.has_more.set(false);
            return;
        }
        let gen = imp.generation.get();
        imp.loading.set(true);
        imp.top_spinner.set_visible(true);
        imp.top_spinner.set_spinning(true);
        let backend = TetherApplication::default().backend();
        let dev_id = self.device().id();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let result = backend
                .get_messages(&dev_id, &thread_id, oldest, PAGE)
                .await;
            let imp = view.imp();
            if imp.generation.get() != gen {
                return;
            }
            imp.loading.set(false);
            imp.top_spinner.set_spinning(false);
            imp.top_spinner.set_visible(false);
            match result {
                Ok(messages) => {
                    imp.has_more.set(messages.len() as u32 >= PAGE);
                    if messages.is_empty() {
                        return;
                    }
                    let adj = imp.scroller.vadjustment();
                    imp.stick_bottom.set(false);
                    imp.scroll_fix.set(Some((adj.upper(), adj.value())));
                    for m in &messages {
                        view.insert_message(m);
                    }
                }
                Err(e) => {
                    debug!("GetMessages(before) failed: {e}");
                    imp.has_more.set(false);
                }
            }
        });
    }

    /// Scroll to the end once the new rows have been allocated.
    fn scroll_to_bottom_soon(&self) {
        let weak = self.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
            if let Some(v) = weak.upgrade() {
                v.imp().stick_bottom.set(true);
                v.scroll_to_bottom();
            }
        });
    }

    fn scroll_to_bottom(&self) {
        let adj = self.imp().scroller.vadjustment();
        adj.set_value((adj.upper() - adj.page_size()).max(0.0));
    }

    /// Add or update a bubble (and its day separator).
    fn insert_message(&self, m: &Message) {
        let imp = self.imp();
        if let Some(existing) = imp.bubbles.borrow().get(&m.id).cloned() {
            let old_date = existing.date_ms();
            existing.update(m);
            if old_date != m.date_ms {
                existing.changed();
            }
            self.index_parts(m);
            return;
        }
        let group = imp
            .conversation
            .borrow()
            .as_ref()
            .map(|c| c.is_group())
            .unwrap_or_else(|| m.addresses.len() > 1);
        let bubble = MessageBubble::new(m, group);
        bubble.set_sims(self.device().snapshot().sims);
        let view = self.clone();
        bubble.connect_request_attachment(move |_, part_id| view.request_attachment(part_id));
        let view = self.clone();
        bubble.connect_open_attachment(move |_, part_id, path, mime| {
            view.open_attachment(part_id, path, mime)
        });
        let view = self.clone();
        bubble.connect_retry(move |b| view.retry(b));
        imp.list.append(&bubble);
        imp.bubbles.borrow_mut().insert(m.id.clone(), bubble);
        self.index_parts(m);

        let day = day_start(m.date_ms);
        let mut seps = imp.separators.borrow_mut();
        match seps.get_mut(&day) {
            Some((_, count)) => *count += 1,
            None => {
                let sep = DaySeparator::new(day);
                imp.list.append(&sep);
                seps.insert(day, (sep, 1));
            }
        }
    }

    fn index_parts(&self, m: &Message) {
        let mut idx = self.imp().part_index.borrow_mut();
        for a in &m.attachments {
            idx.insert(a.part_id.clone(), m.id.clone());
        }
    }

    fn remove_message(&self, id: &str) {
        let imp = self.imp();
        debug!(id, "conversation: remove bubble");
        let Some(bubble) = imp.bubbles.borrow_mut().remove(id) else {
            return;
        };
        let day = day_start(bubble.date_ms());
        imp.list.remove(&bubble);
        let mut seps = imp.separators.borrow_mut();
        if let Some((sep, count)) = seps.get_mut(&day) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                imp.list.remove(sep);
                seps.remove(&day);
            }
        }
    }

    fn on_message_added(&self, m: &Message) {
        let imp = self.imp();
        debug!(id = %m.id, thread = %m.thread_id, open = ?self.thread_id(), kind = m.kind.as_str(), "conversation: message added");
        if imp.compose_mode.get() {
            return;
        }
        if self.thread_id().as_deref() != Some(m.thread_id.as_str()) {
            return;
        }
        // A sent message arriving from the daemon replaces our provisional bubble.
        if m.kind.is_outgoing() {
            let provisional = imp
                .pending
                .borrow()
                .iter()
                .find(|(_, b)| {
                    let pm = b.message();
                    pm.body == m.body && pm.attachments.len() == m.attachments.len()
                })
                .map(|(rid, _)| rid.clone());
            if let Some(rid) = provisional {
                if let Some(b) = imp.pending.borrow_mut().remove(&rid) {
                    let pid = b.message_id();
                    self.remove_message(&pid);
                }
            }
        }
        let was_bottom = imp.stick_bottom.get();
        self.insert_message(m);
        // A reply goes out on the SIM the newest message came in on.
        let sims = self.device().snapshot().sims;
        if let Some(sub_id) = sim_for_thread(std::slice::from_ref(m), &sims) {
            imp.thread_sim.set(Some(sub_id));
            self.apply_default_sim();
        }
        if was_bottom || m.kind.is_outgoing() {
            imp.stick_bottom.set(true);
            self.scroll_to_bottom_soon();
        }
        if m.kind == MessageType::Inbox {
            self.maybe_mark_read();
        }
    }

    fn on_send_result(&self, request_id: &str, ok: bool, error: &str, message_id: &str) {
        let imp = self.imp();
        let Some(bubble) = imp.pending.borrow_mut().remove(request_id) else {
            return;
        };
        if !ok {
            // Keep it so the user can retry; it is no longer "pending".
            bubble.set_failed(error);
            imp.pending
                .borrow_mut()
                .insert(request_id.to_owned(), bubble);
            return;
        }
        let provisional_id = bubble.message_id();
        if imp.bubbles.borrow().contains_key(message_id) {
            self.remove_message(&provisional_id);
            return;
        }
        // Fetch the real message; in new-message mode this also tells us the thread.
        let backend = TetherApplication::default().backend();
        let dev_id = self.device().id();
        let message_id = message_id.to_owned();
        let view = self.clone();
        glib::spawn_future_local(async move {
            match backend.get_message(&dev_id, &message_id).await {
                Ok(m) => {
                    let imp = view.imp();
                    if imp.compose_mode.get() {
                        view.emit_by_name::<()>("thread-opened", &[&m.thread_id]);
                    } else if view.thread_id().as_deref() == Some(m.thread_id.as_str()) {
                        view.remove_message(&provisional_id);
                        imp.stick_bottom.set(true);
                        view.insert_message(&m);
                    }
                }
                Err(e) => {
                    warn!("GetMessage after send failed: {e}");
                    view.remove_message(&provisional_id);
                }
            }
        });
    }

    fn on_attachment_ready(&self, part_id: &str, path: &str) {
        let imp = self.imp();
        let message_id = imp.part_index.borrow().get(part_id).cloned();
        let Some(message_id) = message_id else { return };
        if let Some(bubble) = imp.bubbles.borrow().get(&message_id).cloned() {
            bubble.set_attachment_path(part_id, path);
        }
    }

    fn request_attachment(&self, part_id: &str) {
        let backend = TetherApplication::default().backend();
        let dev_id = self.device().id();
        let part_id = part_id.to_owned();
        let view = self.clone();
        glib::spawn_future_local(async move {
            match backend.request_attachment(&dev_id, &part_id).await {
                Ok(path) if !path.is_empty() => view.on_attachment_ready(&part_id, &path),
                Ok(_) => {} // AttachmentReady will follow
                Err(e) => {
                    debug!(part_id, "RequestAttachment failed: {e}");
                    view.on_attachment_ready(&part_id, "");
                }
            }
        });
    }

    fn open_attachment(&self, part_id: &str, path: &str, mime: &str) {
        if path.is_empty() {
            TetherApplication::default()
                .toast(&gettext("The attachment is still being downloaded"));
            self.request_attachment(part_id);
            return;
        }
        if mime.starts_with("image/") {
            ImageViewer::show(self, path, "");
        } else {
            image_viewer::open_with_default_app(path);
        }
    }

    /// Mark the open thread read when the window is focused (desktop-local).
    pub fn maybe_mark_read(&self) {
        let imp = self.imp();
        if imp.compose_mode.get() {
            return;
        }
        let Some(conv) = imp.conversation.borrow().clone() else {
            return;
        };
        if conv.unread_count() == 0 {
            return;
        }
        let focused = self
            .root()
            .and_downcast::<gtk::Window>()
            .is_some_and(|w| w.is_active());
        if !focused || !self.is_mapped() {
            return;
        }
        let dev = self.device();
        dev.mark_thread_read_local(&conv.thread_id());
        let backend = TetherApplication::default().backend();
        let (dev_id, thread_id) = (dev.id(), conv.thread_id());
        glib::spawn_future_local(async move {
            if let Err(e) = backend.mark_thread_read(&dev_id, &thread_id).await {
                debug!(thread_id, "MarkThreadRead failed: {e}");
            }
        });
    }

    /// Give keyboard focus to the composer.
    pub fn focus_composer(&self) {
        self.imp().composer.focus();
    }

    // ---------------------------------------------------------------------
    // Sending
    // ---------------------------------------------------------------------

    fn send(&self, body: &str, attachments: &[String], sub_id: i32) {
        let imp = self.imp();
        let addresses: Vec<String> = if imp.compose_mode.get() {
            // Anything typed but not yet confirmed counts too.
            let typed = imp.recipient_entry.text().trim().to_owned();
            if !typed.is_empty() {
                self.add_recipient(Recipient {
                    name: String::new(),
                    address: typed,
                });
            }
            imp.recipients
                .borrow()
                .iter()
                .map(|r| r.address.clone())
                .collect()
        } else {
            imp.conversation
                .borrow()
                .as_ref()
                .map(|c| c.addresses())
                .unwrap_or_default()
        };
        if addresses.is_empty() {
            TetherApplication::default().toast(&gettext("Add at least one recipient"));
            imp.recipient_entry.grab_focus();
            return;
        }
        let dev = self.device();
        if !dev.connected() {
            TetherApplication::default().toast(&gettext("The phone is not connected"));
            return;
        }
        let backend = TetherApplication::default().backend();
        let dev_id = dev.id();
        let body = body.to_owned();
        let attachments = attachments.to_vec();
        let thread_id = self.thread_id().unwrap_or_default();
        let view = self.clone();
        imp.composer.clear();
        glib::spawn_future_local(async move {
            match backend
                .send_message(&dev_id, &addresses, &body, sub_id, &attachments)
                .await
            {
                Ok(request_id) => {
                    view.add_provisional(
                        &request_id,
                        &thread_id,
                        &addresses,
                        &body,
                        &attachments,
                        sub_id,
                    );
                }
                Err(e) => {
                    // Translators: a message could not be sent; {error} says why.
                    TetherApplication::default()
                        .toast(&gettext_f("Could not send: {error}", &[("error", &e)]));
                    let imp = view.imp();
                    imp.composer.set_body(&body);
                    for a in &attachments {
                        imp.composer.add_attachment(a);
                    }
                }
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn add_provisional(
        &self,
        request_id: &str,
        thread_id: &str,
        addresses: &[String],
        body: &str,
        attachments: &[String],
        sub_id: i32,
    ) {
        let imp = self.imp();
        if imp.compose_mode.get() {
            // The thread does not exist yet; the send result tells us which it is.
            let placeholder = MessageBubble::new(
                &Message {
                    id: format!("pending:{request_id}"),
                    body: body.to_owned(),
                    date_ms: util::now_ms(),
                    kind: MessageType::Outbox,
                    pending: true,
                    ..Default::default()
                },
                false,
            );
            imp.pending
                .borrow_mut()
                .insert(request_id.to_owned(), placeholder);
            TetherApplication::default().toast(&gettext("Sending…"));
            return;
        }
        let m = Message {
            id: format!("pending:{request_id}"),
            thread_id: thread_id.to_owned(),
            addresses: addresses.to_vec(),
            body: body.to_owned(),
            date_ms: util::now_ms(),
            kind: MessageType::Outbox,
            read: true,
            sub_id,
            mms: addresses.len() > 1 || !attachments.is_empty(),
            subject: String::new(),
            attachments: attachments
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let mime = gio::content_type_guess(Some(std::path::Path::new(p)), &[]).0;
                    Attachment {
                        part_id: format!("local:{request_id}:{i}"),
                        mime: mime.to_string(),
                        size: std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                        name: util::file_name(p),
                        width: 0,
                        height: 0,
                        path: p.clone(),
                    }
                })
                .collect(),
            sender_name: String::new(),
            pending: true,
        };
        imp.stick_bottom.set(true);
        self.insert_message(&m);
        self.scroll_to_bottom_soon();
        if let Some(bubble) = imp.bubbles.borrow().get(&m.id).cloned() {
            imp.pending
                .borrow_mut()
                .insert(request_id.to_owned(), bubble);
        }
    }

    fn retry(&self, bubble: &MessageBubble) {
        let imp = self.imp();
        let m = bubble.message();
        let rid = imp
            .pending
            .borrow()
            .iter()
            .find(|(_, b)| *b == bubble)
            .map(|(r, _)| r.clone());
        if let Some(rid) = rid {
            imp.pending.borrow_mut().remove(&rid);
        }
        self.remove_message(&m.id);
        let attachments: Vec<String> = m.attachments.iter().map(|a| a.path.clone()).collect();
        if m.id.starts_with("pending:") {
            self.send(&m.body, &attachments, m.sub_id);
        } else {
            // A message that failed on the phone side: resend with the same content.
            imp.composer.set_body(&m.body);
            for a in attachments.iter().filter(|p| !p.is_empty()) {
                imp.composer.add_attachment(a);
            }
            imp.composer.focus();
        }
    }

    // ---------------------------------------------------------------------
    // Recipients (new message)
    // ---------------------------------------------------------------------

    fn ensure_contacts(&self) {
        let imp = self.imp();
        if imp.contacts.borrow().is_some() || imp.contacts_loading.get() {
            return;
        }
        let dev = self.device();
        if !dev.has_capability("contacts") {
            *imp.contacts.borrow_mut() = Some(Vec::new());
            return;
        }
        if let Some(cached) = dev.contacts() {
            *imp.contacts.borrow_mut() = Some(cached);
            return;
        }
        imp.contacts_loading.set(true);
        let backend = TetherApplication::default().backend();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let result = backend.get_contacts(&dev.id()).await;
            let imp = view.imp();
            imp.contacts_loading.set(false);
            match result {
                Ok(list) => {
                    dev.set_contacts(list.clone());
                    *imp.contacts.borrow_mut() = Some(list);
                    view.update_suggestions();
                }
                Err(e) => {
                    debug!("GetContacts failed: {e}");
                    *imp.contacts.borrow_mut() = Some(Vec::new());
                }
            }
        });
    }

    fn update_suggestions(&self) {
        let imp = self.imp();
        if !imp.compose_mode.get() {
            return;
        }
        let query = imp.recipient_entry.text().trim().to_lowercase();
        imp.suggestions_list.remove_all();
        if query.is_empty() {
            imp.suggestions.popdown();
            return;
        }
        self.ensure_contacts();
        let digits: String = query.chars().filter(|c| c.is_ascii_digit()).collect();
        let chosen: Vec<String> = imp
            .recipients
            .borrow()
            .iter()
            .map(|r| util::normalize_address(&r.address))
            .collect();
        let contacts = imp.contacts.borrow().clone().unwrap_or_default();
        let mut hits: Vec<(String, String, String)> = Vec::new(); // name, number, photo
        for c in &contacts {
            let name_match = c.display_name.to_lowercase().contains(&query);
            for (kind, number) in &c.phones {
                let norm = util::normalize_address(number);
                if chosen.contains(&norm) {
                    continue;
                }
                let number_match = !digits.is_empty() && norm.contains(&digits);
                if name_match || number_match {
                    hits.push((
                        format!("{} · {kind}", c.display_name),
                        number.clone(),
                        c.photo_path.clone(),
                    ));
                }
            }
            if hits.len() >= 8 {
                break;
            }
        }
        for (label, number, photo) in &hits {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(label))
                .subtitle(glib::markup_escape_text(number))
                .activatable(true)
                .build();
            let name = label.split(" · ").next().unwrap_or_default().to_owned();
            row.add_prefix(&avatar::make(28, &name, photo, false));
            row.set_widget_name(&format!("{name}\u{1f}{number}"));
            imp.suggestions_list.append(&row);
        }
        if hits.is_empty() && (digits.len() >= 3 || query.contains('@')) {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&imp.recipient_entry.text()))
                .subtitle(gettext("Send to this number"))
                .activatable(true)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
            row.set_widget_name(&format!("\u{1f}{}", imp.recipient_entry.text().trim()));
            imp.suggestions_list.append(&row);
        }
        if imp.suggestions_list.row_at_index(0).is_some() {
            imp.suggestions.popup();
        } else {
            imp.suggestions.popdown();
        }
    }

    /// Add a recipient by number (new-message mode) and focus the composer.
    pub fn add_recipient_address(&self, address: &str) {
        self.ensure_contacts();
        self.add_recipient(Recipient {
            name: String::new(),
            address: address.to_owned(),
        });
        self.focus_composer();
    }

    fn add_recipient(&self, r: Recipient) {
        let imp = self.imp();
        let address = r.address.trim().to_owned();
        if address.is_empty() {
            return;
        }
        if r.name.is_empty() && !looks_like_address(&address) {
            // Translators: {address} is what the user typed as a recipient.
            TetherApplication::default().toast(&gettext_f(
                "“{address}” is not a phone number or contact",
                &[("address", &address)],
            ));
            return;
        }
        let norm = util::normalize_address(&address);
        if imp
            .recipients
            .borrow()
            .iter()
            .any(|x| util::normalize_address(&x.address) == norm)
        {
            imp.recipient_entry.set_text("");
            return;
        }
        let name = if r.name.is_empty() {
            imp.contacts
                .borrow()
                .as_deref()
                .and_then(|list| {
                    list.iter()
                        .find(|c| {
                            c.phones
                                .iter()
                                .any(|(_, n)| util::normalize_address(n) == norm)
                        })
                        .map(|c| c.display_name.clone())
                })
                .unwrap_or_default()
        } else {
            r.name
        };
        imp.recipients
            .borrow_mut()
            .push(Recipient { name, address });
        imp.recipient_entry.set_text("");
        imp.suggestions.popdown();
        self.rebuild_recipient_chips();
        self.refresh_header();
        imp.recipient_entry.grab_focus();
    }

    fn rebuild_recipient_chips(&self) {
        let imp = self.imp();
        while let Some(child) = imp.recipient_chips.first_child() {
            imp.recipient_chips.remove(&child);
        }
        for r in imp.recipients.borrow().iter() {
            let chip = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            chip.add_css_class("recipient-chip");
            let label = gtk::Label::new(Some(if r.name.is_empty() {
                &r.address
            } else {
                &r.name
            }));
            label.set_tooltip_text(Some(&r.address));
            chip.append(&label);
            let remove = gtk::Button::from_icon_name("window-close-symbolic");
            remove.add_css_class("flat");
            remove.add_css_class("circular");
            remove.set_tooltip_text(Some(&gettext("Remove recipient")));
            let view = self.clone();
            let addr = r.address.clone();
            remove.connect_clicked(move |_| {
                view.imp()
                    .recipients
                    .borrow_mut()
                    .retain(|x| x.address != addr);
                view.rebuild_recipient_chips();
                view.refresh_header();
            });
            chip.append(&remove);
            imp.recipient_chips.append(&chip);
        }
    }

    pub fn connect_thread_opened<F: Fn(&Self, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "thread-opened",
            false,
            glib::closure_local!(move |v: Self, id: String| f(&v, &id)),
        )
    }
}

/// A phone number (at least three digits, only dialling characters) or an e-mail address.
fn looks_like_address(s: &str) -> bool {
    if s.contains('@') {
        return s.split('@').all(|p| !p.is_empty()) && !s.contains(char::is_whitespace);
    }
    let digits = s.chars().filter(|c| c.is_ascii_digit()).count();
    digits >= 3
        && s.chars()
            .all(|c| c.is_ascii_digit() || " +-().#*".contains(c))
}

#[cfg(test)]
mod tests {
    use super::looks_like_address;

    #[test]
    fn recipient_validation() {
        assert!(looks_like_address("+45 11 22 33 44"));
        assert!(looks_like_address("112"));
        assert!(looks_like_address("ada@example.org"));
        assert!(!looks_like_address("Group hello"));
        assert!(!looks_like_address("12"));
        assert!(!looks_like_address("@x"));
    }
}
