// SPDX-License-Identifier: GPL-3.0-or-later
//! Messages tab: thread list (search, unread badges, "New message") on the
//! left and the [`ConversationView`] on the right, in a nested split view
//! that collapses on narrow widths.

use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;
use tracing::debug;

use crate::application::TetherApplication;
use crate::backend::Conversation;
use crate::i18n::gettext;
use crate::models::{ConversationObject, DeviceObject};
use crate::widgets::{ConversationView, ThreadRow};

/// Below this width the thread list and the conversation stack.
const NARROW_PX: f64 = 760.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MessagesView {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub split: adw::NavigationSplitView,
        pub search: gtk::SearchEntry,
        pub new_button: gtk::Button,
        pub thread_list: gtk::ListBox,
        pub filter: OnceCell<gtk::CustomFilter>,
        pub results_header: gtk::Label,
        pub results_list: gtk::ListBox,
        pub list_stack: gtk::Stack,
        pub content_stack: gtk::Stack,
        pub conversation: OnceCell<ConversationView>,
        pub current_thread: RefCell<Option<String>>,
        pub query: RefCell<String>,
        pub search_generation: Cell<u32>,
        pub selecting: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessagesView {
        const NAME: &'static str = "TetherMessagesView";
        type Type = super::MessagesView;
        type ParentType = adw::BreakpointBin;
    }

    impl ObjectImpl for MessagesView {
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
    impl WidgetImpl for MessagesView {}
    impl BreakpointBinImpl for MessagesView {}
}

glib::wrapper! {
    pub struct MessagesView(ObjectSubclass<imp::MessagesView>)
        @extends adw::BreakpointBin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessagesView {
    pub fn new(device: &DeviceObject) -> Self {
        let view: Self = glib::Object::new();
        view.imp().device.set(device.clone()).expect("fresh view");
        view.bind_device(device);
        view
    }

    fn device(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.set_size_request(300, 300);

        // --- Sidebar: search + list -------------------------------------------
        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        toolbar.set_margin_start(8);
        toolbar.set_margin_end(8);
        toolbar.set_margin_top(6);
        toolbar.set_margin_bottom(6);
        imp.search.set_hexpand(true);
        imp.search
            .set_placeholder_text(Some(&gettext("Search conversations and messages")));
        toolbar.append(&imp.search);
        imp.new_button.set_icon_name("list-add-symbolic");
        imp.new_button
            .set_tooltip_text(Some(&gettext("New message")));
        imp.new_button.add_css_class("flat");
        toolbar.append(&imp.new_button);

        imp.thread_list.add_css_class("navigation-sidebar");
        imp.thread_list.add_css_class("thread-list");
        imp.thread_list
            .set_selection_mode(gtk::SelectionMode::Single);
        let no_threads = adw::StatusPage::builder()
            .icon_name("chat-message-new-symbolic")
            .title(gettext("No conversations"))
            .description(gettext(
                "Messages from the phone appear here once they are synced.",
            ))
            .build();
        no_threads.add_css_class("compact");
        imp.thread_list.set_placeholder(Some(&no_threads));

        // Translators: heading above the messages that match the search.
        imp.results_header.set_text(&gettext("Messages"));
        imp.results_header.add_css_class("heading");
        imp.results_header.set_xalign(0.0);
        imp.results_header.set_margin_start(14);
        imp.results_header.set_margin_top(12);
        imp.results_header.set_margin_bottom(4);
        imp.results_header.set_visible(false);
        imp.results_list.add_css_class("navigation-sidebar");
        imp.results_list
            .set_selection_mode(gtk::SelectionMode::None);
        imp.results_list.set_visible(false);
        let view = self.clone();
        imp.results_list.connect_row_activated(move |_, row| {
            if let Some(r) = row.downcast_ref::<ThreadRow>() {
                view.open_thread(&r.thread_id(), false);
            }
        });

        let lists = gtk::Box::new(gtk::Orientation::Vertical, 0);
        lists.append(&imp.thread_list);
        lists.append(&imp.results_header);
        lists.append(&imp.results_list);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&lists)
            .build();
        let loading = gtk::Spinner::builder()
            .spinning(true)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .width_request(32)
            .height_request(32)
            .build();
        imp.list_stack.add_named(&loading, Some("loading"));
        imp.list_stack.add_named(&scroller, Some("list"));
        imp.list_stack.set_vexpand(true);

        let footnote = gtk::Label::new(Some(&gettext("Read status is not synced to the phone")));
        footnote.add_css_class("caption");
        footnote.add_css_class("dim-label");
        footnote.set_margin_top(6);
        footnote.set_margin_bottom(6);
        footnote.set_wrap(true);
        footnote.set_justify(gtk::Justification::Center);

        let sidebar_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar_box.append(&toolbar);
        sidebar_box.append(&imp.list_stack);
        sidebar_box.append(&footnote);
        let sidebar_page = adw::NavigationPage::builder()
            .title(gettext("Conversations"))
            .child(&sidebar_box)
            .build();

        // --- Content -----------------------------------------------------------
        let placeholder = adw::StatusPage::builder()
            .icon_name("chat-message-new-symbolic")
            .title(gettext("Select a conversation"))
            .description(gettext("Pick a thread on the left or start a new message."))
            .build();
        let new_btn = gtk::Button::builder()
            .label(gettext("New message"))
            .halign(gtk::Align::Center)
            .build();
        new_btn.add_css_class("pill");
        new_btn.add_css_class("suggested-action");
        let view = self.clone();
        new_btn.connect_clicked(move |_| view.start_new());
        placeholder.set_child(Some(&new_btn));
        let placeholder_header = adw::HeaderBar::new();
        // Nested inside the device page header: no second set of window buttons.
        placeholder_header.set_show_start_title_buttons(false);
        placeholder_header.set_show_end_title_buttons(false);
        placeholder_header.set_show_title(false);
        let placeholder_view = adw::ToolbarView::new();
        placeholder_view.add_top_bar(&placeholder_header);
        placeholder_view.set_content(Some(&placeholder));
        imp.content_stack
            .add_named(&placeholder_view, Some("placeholder"));
        let content_page = adw::NavigationPage::builder()
            .title(gettext("Conversation"))
            .child(&imp.content_stack)
            .build();

        imp.split.set_sidebar(Some(&sidebar_page));
        imp.split.set_content(Some(&content_page));
        imp.split.set_min_sidebar_width(260.0);
        imp.split.set_max_sidebar_width(340.0);
        imp.split.set_sidebar_width_fraction(0.34);
        self.set_child(Some(&imp.split));

        let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            NARROW_PX,
            adw::LengthUnit::Px,
        ));
        bp.add_setter(&imp.split, "collapsed", Some(&true.to_value()));
        self.add_breakpoint(bp);

        // --- Behaviour -----------------------------------------------------------
        let view = self.clone();
        imp.new_button.connect_clicked(move |_| view.start_new());
        let view = self.clone();
        imp.thread_list.connect_row_selected(move |_, row| {
            if view.imp().selecting.get() {
                return;
            }
            if let Some(r) = row.and_then(|r| r.downcast_ref::<ThreadRow>().cloned()) {
                view.open_thread(&r.thread_id(), false);
            }
        });
        let view = self.clone();
        imp.search.connect_search_changed(move |e| {
            view.set_query(e.text().trim());
        });
        let view = self.clone();
        imp.search.connect_stop_search(move |e| {
            e.set_text("");
            view.set_query("");
        });
    }

    fn bind_device(&self, device: &DeviceObject) {
        let imp = self.imp();
        let conversation = ConversationView::new(device);
        imp.content_stack
            .add_named(&conversation, Some("conversation"));
        let view = self.clone();
        conversation.connect_thread_opened(move |_, id| view.open_thread(id, true));
        imp.conversation.set(conversation).expect("fresh view");

        // Filtered thread list.
        let view = self.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
            let query = view.imp().query.borrow().to_lowercase();
            if query.is_empty() {
                return true;
            }
            let Some(conv) = obj.downcast_ref::<ConversationObject>() else {
                return false;
            };
            let c = conv.conversation();
            c.title().to_lowercase().contains(&query)
                || c.snippet.to_lowercase().contains(&query)
                || c.addresses
                    .iter()
                    .any(|a| crate::util::normalize_address(a).contains(&query))
        });
        let model =
            gtk::FilterListModel::new(Some(device.conversations().clone()), Some(filter.clone()));
        imp.filter.set(filter).expect("fresh view");
        imp.thread_list.bind_model(Some(&model), |item| {
            let conv = item
                .downcast_ref::<ConversationObject>()
                .expect("conversation store holds ConversationObject");
            ThreadRow::new(conv).upcast()
        });
        // Rows are recreated when threads move; keep the selection on the open thread.
        let view = self.clone();
        model.connect_items_changed(move |_, _, _, _| view.reselect_current());

        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_conversations_changed(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.imp().list_stack.set_visible_child_name("list");
                    v.reselect_current();
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_open_thread(move |_, id| {
                if let Some(v) = weak.upgrade() {
                    v.open_thread(id, true);
                }
            }));

        imp.list_stack
            .set_visible_child_name(if device.conversations_loaded() {
                "list"
            } else {
                "loading"
            });
        imp.content_stack.set_visible_child_name("placeholder");
    }

    fn reselect_current(&self) {
        let imp = self.imp();
        let Some(current) = imp.current_thread.borrow().clone() else {
            return;
        };
        imp.selecting.set(true);
        let mut i = 0;
        let mut found = false;
        while let Some(row) = imp.thread_list.row_at_index(i) {
            if row
                .downcast_ref::<ThreadRow>()
                .is_some_and(|r| r.thread_id() == current)
            {
                if !row.is_selected() {
                    imp.thread_list.select_row(Some(&row));
                }
                found = true;
                break;
            }
            i += 1;
        }
        if !found {
            imp.thread_list.unselect_all();
        }
        imp.selecting.set(false);
    }

    fn set_query(&self, query: &str) {
        let imp = self.imp();
        *imp.query.borrow_mut() = query.to_owned();
        if let Some(f) = imp.filter.get() {
            f.changed(gtk::FilterChange::Different);
        }
        imp.results_list.remove_all();
        let show = query.chars().count() >= 2 && self.device().has_capability("messages");
        imp.results_header.set_visible(show);
        imp.results_list.set_visible(show);
        if !show {
            return;
        }
        let gen = imp.search_generation.get().wrapping_add(1);
        imp.search_generation.set(gen);
        let backend = TetherApplication::default().backend();
        let dev = self.device();
        let query = query.to_owned();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let result = backend.search_messages(&dev.id(), &query, 40).await;
            let imp = view.imp();
            if imp.search_generation.get() != gen {
                return;
            }
            match result {
                Ok(hits) => {
                    imp.results_list.remove_all();
                    for m in hits {
                        let base = dev
                            .find_conversation(&m.thread_id)
                            .map(|c| c.conversation())
                            .unwrap_or_else(|| Conversation {
                                thread_id: m.thread_id.clone(),
                                addresses: m.addresses.clone(),
                                display_name: m.sender_name.clone(),
                                ..Default::default()
                            });
                        let synthetic = Conversation {
                            snippet: crate::util::snippet_for(&m),
                            date_ms: m.date_ms,
                            unread_count: 0,
                            ..base
                        };
                        imp.results_list
                            .append(&ThreadRow::new(&ConversationObject::new(synthetic)));
                    }
                    if imp.results_list.row_at_index(0).is_none() {
                        let none = gtk::Label::new(Some(&gettext("No matching messages")));
                        none.add_css_class("dim-label");
                        none.set_margin_top(8);
                        none.set_margin_bottom(8);
                        let row = gtk::ListBoxRow::new();
                        row.set_activatable(false);
                        row.set_selectable(false);
                        row.set_child(Some(&none));
                        imp.results_list.append(&row);
                    }
                }
                Err(e) => debug!("SearchMessages failed: {e}"),
            }
        });
    }

    /// Open a thread; `focus` also puts the caret in the composer.
    pub fn open_thread(&self, thread_id: &str, focus: bool) {
        let imp = self.imp();
        let dev = self.device();
        let Some(conv) = dev.find_conversation(thread_id) else {
            // Not in the list yet (brand-new thread): fetch and retry once.
            debug!(thread_id, "thread not in the list yet; refreshing");
            TetherApplication::default().fetch_conversations(&dev);
            let view = self.clone();
            let id = thread_id.to_owned();
            glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
                if view.device().find_conversation(&id).is_some() {
                    view.open_thread(&id, focus);
                }
            });
            return;
        };
        *imp.current_thread.borrow_mut() = Some(thread_id.to_owned());
        if let Some(c) = imp.conversation.get() {
            c.set_thread(&conv);
        }
        imp.content_stack.set_visible_child_name("conversation");
        self.reselect_current();
        imp.split.set_show_content(true);
        if focus {
            if let Some(c) = imp.conversation.get() {
                c.focus_composer();
            }
        }
    }

    /// Start the new-message flow.
    pub fn start_new(&self) {
        let imp = self.imp();
        *imp.current_thread.borrow_mut() = None;
        imp.selecting.set(true);
        imp.thread_list.unselect_all();
        imp.selecting.set(false);
        if let Some(c) = imp.conversation.get() {
            c.start_new();
        }
        imp.content_stack.set_visible_child_name("conversation");
        imp.split.set_show_content(true);
    }

    /// Start a new message with `address` as the first recipient.
    pub fn start_new_to(&self, address: &str) {
        self.start_new();
        if let Some(c) = self.imp().conversation.get() {
            c.add_recipient_address(address);
        }
    }

    /// The thread currently on screen, if the conversation pane is showing.
    pub fn visible_thread(&self) -> Option<String> {
        let imp = self.imp();
        if imp.content_stack.visible_child_name().as_deref() != Some("conversation") {
            return None;
        }
        if imp.split.is_collapsed() && !imp.split.shows_content() {
            return None;
        }
        imp.current_thread.borrow().clone()
    }

    /// The tab became visible.
    pub fn shown(&self) {
        if let Some(c) = self.imp().conversation.get() {
            c.maybe_mark_read();
        }
    }

    /// The window regained focus.
    pub fn window_focused(&self) {
        self.shown();
    }
}
