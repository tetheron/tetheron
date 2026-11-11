// SPDX-License-Identifier: GPL-3.0-or-later
//! Content page for one device: a header bar with the Overview / Messages /
//! Photos / Files switcher, an `AdwViewStack` with the four views, a bottom
//! `AdwViewSwitcherBar` when narrow (via `AdwBreakpointBin`), and a drop
//! target that sends dropped files to the phone.

use std::cell::{OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};

use crate::application::TetherApplication;
use crate::models::DeviceObject;
use crate::widgets::{FilesView, MessagesView, OverviewPage, PhotosView};

/// The four tabs of a device page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceTab {
    Overview,
    Messages,
    Photos,
    Files,
}

impl DeviceTab {
    fn name(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Messages => "messages",
            Self::Photos => "photos",
            Self::Files => "files",
        }
    }
}

/// Below this width the switcher moves to the bottom bar.
const NARROW_PX: f64 = 600.0;
/// Below this width even the bottom bar does not fit four tabs; a compact
/// icon-over-label switcher replaces the header title instead.
const TINY_PX: f64 = 470.0;

/// Which switcher arrangement is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    #[default]
    Wide,
    Bar,
    Tiny,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct DevicePage {
        pub device: OnceCell<DeviceObject>,
        pub overlay: gtk::Overlay,
        pub toolbar: adw::ToolbarView,
        pub header: adw::HeaderBar,
        pub title_stack: gtk::Stack,
        pub switcher: adw::ViewSwitcher,
        pub narrow_switcher: adw::ViewSwitcher,
        pub window_title: adw::WindowTitle,
        pub stack: adw::ViewStack,
        pub switcher_bar: adw::ViewSwitcherBar,
        pub drop_hint: gtk::Box,
        pub drop_label: gtk::Label,
        pub overview: OnceCell<OverviewPage>,
        pub messages: OnceCell<MessagesView>,
        pub photos: OnceCell<PhotosView>,
        pub files: OnceCell<FilesView>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub layout: std::cell::Cell<Layout>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DevicePage {
        const NAME: &'static str = "TetherDevicePage";
        type Type = super::DevicePage;
        type ParentType = adw::BreakpointBin;
    }

    impl ObjectImpl for DevicePage {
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
    impl WidgetImpl for DevicePage {}
    impl BreakpointBinImpl for DevicePage {}
}

glib::wrapper! {
    pub struct DevicePage(ObjectSubclass<imp::DevicePage>)
        @extends adw::BreakpointBin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl DevicePage {
    pub fn new(device: &DeviceObject) -> Self {
        let page: Self = glib::Object::new();
        page.imp().device.set(device.clone()).expect("fresh page");
        page.bind_device(device);
        page
    }

    /// The device object this page is bound to.
    pub fn device_object(&self) -> DeviceObject {
        self.imp().device.get().expect("device set").clone()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        // BreakpointBin ignores the child's minimum size; declare our own.
        self.set_size_request(320, 360);

        // --- Header with the tab switcher ---------------------------------
        imp.switcher.set_stack(Some(&imp.stack));
        imp.switcher.set_policy(adw::ViewSwitcherPolicy::Wide);
        imp.narrow_switcher.set_stack(Some(&imp.stack));
        imp.narrow_switcher
            .set_policy(adw::ViewSwitcherPolicy::Narrow);
        imp.title_stack.add_named(&imp.switcher, Some("switcher"));
        imp.title_stack.add_named(&imp.window_title, Some("title"));
        imp.title_stack
            .add_named(&imp.narrow_switcher, Some("narrow-switcher"));
        imp.title_stack
            .set_transition_type(gtk::StackTransitionType::Crossfade);
        imp.header.set_title_widget(Some(&imp.title_stack));

        imp.switcher_bar.set_stack(Some(&imp.stack));
        imp.switcher_bar.set_reveal(false);

        imp.stack.set_vexpand(true);
        imp.toolbar.add_top_bar(&imp.header);
        imp.toolbar.set_content(Some(&imp.stack));
        imp.toolbar.add_bottom_bar(&imp.switcher_bar);

        // --- Drop hint overlay ------------------------------------------------
        imp.drop_hint.set_orientation(gtk::Orientation::Vertical);
        imp.drop_hint.set_spacing(12);
        imp.drop_hint.set_halign(gtk::Align::Fill);
        imp.drop_hint.set_valign(gtk::Align::Fill);
        imp.drop_hint.add_css_class("drop-hint");
        imp.drop_hint.set_visible(false);
        imp.drop_hint.set_can_target(false);
        let icon = gtk::Image::from_icon_name("document-send-symbolic");
        icon.set_pixel_size(64);
        icon.set_vexpand(true);
        icon.set_valign(gtk::Align::End);
        imp.drop_hint.append(&icon);
        imp.drop_label.add_css_class("title-2");
        imp.drop_label.set_vexpand(true);
        imp.drop_label.set_valign(gtk::Align::Start);
        imp.drop_label.set_wrap(true);
        imp.drop_label.set_justify(gtk::Justification::Center);
        imp.drop_hint.append(&imp.drop_label);

        imp.overlay.set_child(Some(&imp.toolbar));
        imp.overlay.add_overlay(&imp.drop_hint);
        self.set_child(Some(&imp.overlay));

        // Narrow layout: title in the header, switcher at the bottom. Tiny
        // layout: compact switcher in the header, no bottom bar. Breakpoints
        // are evaluated in order of addition; the last matching one wins.
        for (width, layout, fallback) in [
            (NARROW_PX, Layout::Bar, Layout::Wide),
            (TINY_PX, Layout::Tiny, Layout::Bar),
        ] {
            let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxWidth,
                width,
                adw::LengthUnit::Px,
            ));
            let page = self.clone();
            bp.connect_apply(move |_| {
                page.imp().layout.set(layout);
                page.update_switcher_visibility();
            });
            let page = self.clone();
            bp.connect_unapply(move |_| {
                page.imp().layout.set(fallback);
                page.update_switcher_visibility();
            });
            self.add_breakpoint(bp);
        }

        // --- Drop target: files → phone -----------------------------------------
        let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let page = self.clone();
        target.connect_accept(move |_, _| page.can_receive_files());
        let page = self.clone();
        target.connect_enter(move |_, _, _| {
            page.imp().drop_hint.set_visible(true);
            page.add_css_class("drop-active");
            gdk::DragAction::COPY
        });
        let page = self.clone();
        target.connect_leave(move |_| page.hide_drop_hint());
        let page = self.clone();
        target.connect_drop(move |_, value, _, _| {
            page.hide_drop_hint();
            let Ok(list) = value.get::<gdk::FileList>() else {
                return false;
            };
            let paths: Vec<std::path::PathBuf> =
                list.files().iter().filter_map(|f| f.path()).collect();
            if paths.is_empty() {
                return false;
            }
            TetherApplication::default().send_files(&page.device_object(), paths);
            true
        });
        self.add_controller(target);
    }

    fn hide_drop_hint(&self) {
        self.imp().drop_hint.set_visible(false);
        self.remove_css_class("drop-active");
    }

    fn can_receive_files(&self) -> bool {
        let d = self.device_object();
        d.connected() && d.has_capability("files")
    }

    fn bind_device(&self, device: &DeviceObject) {
        let imp = self.imp();
        let overview = OverviewPage::new(device);
        let messages = MessagesView::new(device);
        let photos = PhotosView::new(device);
        let files = FilesView::new(device);

        let p = imp.stack.add_titled_with_icon(
            &overview,
            Some("overview"),
            "Overview",
            "phone-symbolic",
        );
        p.set_use_underline(false);
        let p = imp.stack.add_titled_with_icon(
            &messages,
            Some("messages"),
            "Messages",
            "chat-message-new-symbolic",
        );
        p.set_use_underline(false);
        imp.stack.add_titled_with_icon(
            &photos,
            Some("photos"),
            "Photos",
            "image-x-generic-symbolic",
        );
        imp.stack
            .add_titled_with_icon(&files, Some("files"), "Files", "folder-symbolic");

        imp.overview.set(overview).expect("fresh page");
        imp.messages.set(messages).expect("fresh page");
        imp.photos.set(photos).expect("fresh page");
        imp.files.set(files).expect("fresh page");

        let weak = self.downgrade();
        let id = device.connect_notify_local(None, move |_, pspec| {
            if let Some(page) = weak.upgrade() {
                match pspec.name() {
                    "name" | "model" | "manufacturer" | "os-version" | "connected" | "paired"
                    | "unread-messages" | "status-line" => page.refresh(),
                    _ => {}
                }
            }
        });
        imp.handlers.borrow_mut().push(id);

        let weak = self.downgrade();
        imp.stack.connect_visible_child_notify(move |_| {
            if let Some(page) = weak.upgrade() {
                page.tab_shown();
            }
        });
        self.refresh();
    }

    /// Re-evaluate title, badges and which tabs are available.
    fn refresh(&self) {
        let imp = self.imp();
        let dev = self.device_object();
        let snap = dev.snapshot();
        imp.window_title.set_title(&snap.name);
        imp.window_title
            .set_subtitle(&crate::util::status_line(&snap));

        let can = |cap: &str| snap.paired && snap.has_capability(cap);
        if let Some(m) = imp.messages.get() {
            let page = imp.stack.page(m);
            page.set_visible(can("messages"));
            let unread = dev.unread_messages();
            page.set_badge_number(unread);
            page.set_needs_attention(unread > 0);
        }
        if let Some(p) = imp.photos.get() {
            imp.stack.page(p).set_visible(can("photos"));
        }
        if let Some(f) = imp.files.get() {
            imp.stack.page(f).set_visible(can("files"));
        }
        // Fall back to the overview when the visible tab disappears.
        if let Some(child) = imp.stack.visible_child() {
            if !imp.stack.page(&child).is_visible() {
                imp.stack.set_visible_child_name("overview");
            }
        }
        self.update_switcher_visibility();
    }

    fn visible_tab_count(&self) -> u32 {
        let imp = self.imp();
        let pages = imp.stack.pages();
        (0..pages.n_items())
            .filter_map(|i| pages.item(i).and_downcast::<adw::ViewStackPage>())
            .filter(|p| p.is_visible())
            .count() as u32
    }

    fn update_switcher_visibility(&self) {
        let imp = self.imp();
        let multi = self.visible_tab_count() > 1;
        let layout = imp.layout.get();
        imp.switcher_bar
            .set_reveal(multi && layout == Layout::Bar);
        imp.title_stack
            .set_visible_child_name(match (multi, layout) {
                (false, _) | (true, Layout::Bar) => "title",
                (true, Layout::Wide) => "switcher",
                (true, Layout::Tiny) => "narrow-switcher",
            });
    }

    /// Called by the window whenever this page becomes the visible one.
    pub fn shown(&self) {
        self.tab_shown();
    }

    /// The window regained focus: let the visible view mark threads read.
    pub fn window_focused(&self) {
        if let Some(m) = self.imp().messages.get() {
            if self.imp().stack.visible_child_name().as_deref() == Some("messages") {
                m.window_focused();
            }
        }
    }

    fn tab_shown(&self) {
        let imp = self.imp();
        match imp.stack.visible_child_name().as_deref() {
            Some("messages") => {
                if let Some(m) = imp.messages.get() {
                    m.shown();
                }
            }
            Some("photos") => {
                if let Some(p) = imp.photos.get() {
                    p.shown();
                }
            }
            _ => {}
        }
    }

    /// Switch to a tab.
    pub fn show_tab(&self, tab: DeviceTab) {
        self.imp().stack.set_visible_child_name(tab.name());
    }

    /// Open a thread in the Messages tab and focus the composer.
    pub fn open_thread(&self, thread_id: &str) {
        self.show_tab(DeviceTab::Messages);
        if let Some(m) = self.imp().messages.get() {
            m.open_thread(thread_id, true);
        }
    }

    /// The thread the Messages tab currently shows, if that tab is visible.
    pub fn visible_thread(&self) -> Option<String> {
        let imp = self.imp();
        if imp.stack.visible_child_name().as_deref() != Some("messages") {
            return None;
        }
        imp.messages.get().and_then(|m| m.visible_thread())
    }

    /// Focus the reply entry of the notification `key`. Returns false if not found.
    pub fn focus_reply(&self, key: &str) -> bool {
        self.imp()
            .overview
            .get()
            .is_some_and(|o| o.focus_reply(key))
    }
}
