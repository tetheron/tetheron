// SPDX-License-Identifier: GPL-3.0-or-later
//! Content page for one device: a header bar with the Overview / Messages /
//! Calls / Photos / Files switcher, an `AdwViewStack` with the views, a
//! bottom `AdwViewSwitcherBar` when narrow (via `AdwBreakpointBin`), an
//! `AdwBanner` while a call is live (reopens the in-call window), and a drop
//! target that sends dropped files to the phone.

use std::cell::{OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};

use crate::application::TetherApplication;
use crate::i18n::gettext;
use crate::models::DeviceObject;
use crate::widgets::{AppsView, CallsView, FilesView, MessagesView, OverviewPage, PhotosView};

/// The tabs of a device page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceTab {
    Overview,
    Messages,
    Calls,
    Apps,
    Photos,
    Files,
}

impl DeviceTab {
    fn name(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Messages => "messages",
            Self::Calls => "calls",
            Self::Apps => "apps",
            Self::Photos => "photos",
            Self::Files => "files",
        }
    }
}

/// Below this width the switcher moves to the bottom bar.
const NARROW_PX: f64 = 600.0;
/// Which switcher arrangement is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    #[default]
    Wide,
    Bar,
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
        pub window_title: adw::WindowTitle,
        pub stack: adw::ViewStack,
        pub switcher_bar: adw::ViewSwitcherBar,
        pub drop_hint: gtk::Box,
        pub drop_label: gtk::Label,
        pub overview: OnceCell<OverviewPage>,
        pub messages: OnceCell<MessagesView>,
        pub calls: OnceCell<CallsView>,
        pub apps: OnceCell<AppsView>,
        pub call_banner: adw::Banner,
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
        imp.title_stack.add_named(&imp.switcher, Some("switcher"));
        imp.title_stack.add_named(&imp.window_title, Some("title"));

        imp.title_stack
            .set_transition_type(gtk::StackTransitionType::Crossfade);
        // Size to the visible child only, or the wide switcher's width would
        // become the header's minimum.
        imp.title_stack.set_hhomogeneous(false);
        imp.title_stack.set_interpolate_size(true);
        imp.header.set_title_widget(Some(&imp.title_stack));

        imp.switcher_bar.set_stack(Some(&imp.stack));
        imp.switcher_bar.set_reveal(false);

        imp.stack.set_vexpand(true);
        imp.toolbar.add_top_bar(&imp.header);
        imp.call_banner.set_revealed(false);
        imp.call_banner.add_css_class("call-banner-bar");
        let page = self.clone();
        imp.call_banner.connect_button_clicked(move |_| {
            let app = TetherApplication::default();
            let dev = page.device_object();
            if crate::backend::calls::in_call(&dev.calls()) {
                app.open_in_call(&dev);
            } else {
                app.call_ui().present_banner(&app, &dev);
            }
        });
        imp.toolbar.add_top_bar(&imp.call_banner);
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

        // Narrow layout: title in the header, switcher at the bottom.
        let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            NARROW_PX,
            adw::LengthUnit::Px,
        ));
        let page = self.clone();
        bp.connect_apply(move |_| {
            page.imp().layout.set(Layout::Bar);
            page.update_switcher_visibility();
        });
        let page = self.clone();
        bp.connect_unapply(move |_| {
            page.imp().layout.set(Layout::Wide);
            page.update_switcher_visibility();
        });
        self.add_breakpoint(bp);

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
        let calls = CallsView::new(device);
        let apps = AppsView::new(device);
        let photos = PhotosView::new(device);
        let files = FilesView::new(device);

        let p = imp.stack.add_titled_with_icon(
            &overview,
            Some("overview"),
            &gettext("Overview"),
            "phone-symbolic",
        );
        p.set_use_underline(false);
        let p = imp.stack.add_titled_with_icon(
            &messages,
            Some("messages"),
            &gettext("Messages"),
            "chat-message-new-symbolic",
        );
        p.set_use_underline(false);
        imp.stack.add_titled_with_icon(
            &calls,
            Some("calls"),
            &gettext("Calls"),
            "call-start-symbolic",
        );
        imp.stack.add_titled_with_icon(
            &apps,
            Some("apps"),
            &gettext("Apps"),
            "view-app-grid-symbolic",
        );
        imp.stack.add_titled_with_icon(
            &photos,
            Some("photos"),
            &gettext("Photos"),
            "image-x-generic-symbolic",
        );
        imp.stack
            .add_titled_with_icon(&files, Some("files"), &gettext("Files"), "folder-symbolic");

        imp.overview.set(overview).expect("fresh page");
        imp.messages.set(messages).expect("fresh page");
        imp.calls.set(calls).expect("fresh page");
        imp.apps.set(apps).expect("fresh page");
        imp.photos.set(photos).expect("fresh page");
        imp.files.set(files).expect("fresh page");

        let weak = self.downgrade();
        let id = device.connect_notify_local(None, move |_, pspec| {
            if let Some(page) = weak.upgrade() {
                match pspec.name() {
                    "name" | "model" | "manufacturer" | "os-version" | "connected" | "paired"
                    | "unread-messages" | "status-line" | "missed-calls" | "capabilities" => {
                        page.refresh()
                    }
                    _ => {}
                }
            }
        });
        imp.handlers.borrow_mut().push(id);

        let weak = self.downgrade();
        let id = device.connect_calls_changed(move |_| {
            if let Some(page) = weak.upgrade() {
                page.refresh_call_banner();
            }
        });
        imp.handlers.borrow_mut().push(id);
        // The banner shows a running timer.
        let weak = self.downgrade();
        glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
            let Some(page) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if page.imp().call_banner.is_revealed() && page.is_mapped() {
                page.refresh_call_banner();
            }
            glib::ControlFlow::Continue
        });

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
        if let Some(c) = imp.calls.get() {
            let page = imp.stack.page(c);
            page.set_visible(dev.call_caps().tab());
            let missed = dev.missed_calls();
            page.set_badge_number(missed);
            page.set_needs_attention(missed > 0);
        }
        if let Some(a) = imp.apps.get() {
            imp.stack.page(a).set_visible(can("apps"));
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
        self.refresh_call_banner();
    }

    /// "On a call with Ada · 3:21 [Return to call]" while a call is live.
    fn refresh_call_banner(&self) {
        let imp = self.imp();
        let dev = self.device_object();
        let calls = dev.calls();
        let summary = if dev.call_caps().calls {
            crate::calls::call_summary(&calls, true)
        } else {
            None
        };
        match summary {
            Some(text) => {
                imp.call_banner.set_title(&glib::markup_escape_text(&text));
                imp.call_banner.set_button_label(Some(
                    &if crate::backend::calls::in_call(&calls) {
                        gettext("Return to Call")
                    } else {
                        // Translators: button on the banner about a ringing
                        // call; it shows the incoming-call window again.
                        gettext("Show")
                    },
                ));
                imp.call_banner.set_revealed(true);
            }
            None => imp.call_banner.set_revealed(false),
        }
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
        imp.switcher_bar.set_reveal(multi && layout != Layout::Wide);
        imp.title_stack
            .set_visible_child_name(match (multi, layout) {
                (false, _) | (true, Layout::Bar) => "title",
                (true, Layout::Wide) => "switcher",
            });
    }

    /// Called by the window whenever this page becomes the visible one.
    pub fn shown(&self) {
        // Capabilities may have changed without a property notify.
        self.refresh();
        self.tab_shown();
    }

    /// The window regained focus: let the visible view mark threads read /
    /// missed calls seen.
    pub fn window_focused(&self) {
        match self.imp().stack.visible_child_name().as_deref() {
            Some("messages") => {
                if let Some(m) = self.imp().messages.get() {
                    m.window_focused();
                }
            }
            Some("calls") => {
                if let Some(c) = self.imp().calls.get() {
                    c.shown();
                }
            }
            _ => {}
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
            Some("calls") => {
                if let Some(c) = imp.calls.get() {
                    c.shown();
                }
            }
            Some("photos") => {
                if let Some(p) = imp.photos.get() {
                    p.shown();
                }
            }
            Some("apps") => {
                if let Some(a) = imp.apps.get() {
                    a.shown();
                }
            }
            _ => {}
        }
    }

    /// Show the Calls tab; with a number, put it in the dialer.
    pub fn show_calls(&self, number: Option<&str>) {
        self.show_tab(DeviceTab::Calls);
        if let Some(c) = self.imp().calls.get() {
            if number.is_some() {
                c.show_dialer(number);
            }
        }
    }

    /// New message to `number` in the Messages tab.
    pub fn compose_to(&self, number: &str) {
        self.show_tab(DeviceTab::Messages);
        if let Some(m) = self.imp().messages.get() {
            m.start_new_to(number);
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
