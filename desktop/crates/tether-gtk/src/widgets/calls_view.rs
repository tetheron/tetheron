// SPDX-License-Identifier: GPL-3.0-or-later
//! Calls tab: Bluetooth call-audio status, the call log (day headers,
//! infinite scroll through `GetCallLog(before_ms)`, call back / message) and
//! the [`Dialer`]. Wide: log and dialer side by side. Narrow: a Recents /
//! Keypad toggle shows one at a time. `MarkCallsSeen` is called whenever the
//! tab is visible in a focused window and there are unseen missed calls.

use std::cell::{Cell, OnceCell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};
use tracing::warn;

use crate::application::TetherApplication;
use crate::backend::calls::{merge_call_log, next_page_before, sim_for_number};
use crate::backend::CallLogEntry;
use crate::i18n::gettext;
use crate::models::{reconcile_call_log, CallLogObject, DeviceObject};
use crate::util;
use crate::widgets::{BtStatusRow, CallLogRow, Dialer};

/// Below this width only one of log / dialer is shown.
const NARROW_PX: f64 = 720.0;
/// Entries per `GetCallLog` page.
const PAGE: u32 = 40;
/// Start loading the next page this close to the bottom (px).
const LOAD_MORE_THRESHOLD: f64 = 400.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct CallsView {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub toggle_box: gtk::Box,
        pub recents_toggle: gtk::ToggleButton,
        pub keypad_toggle: gtk::ToggleButton,
        pub panes: gtk::Box,
        pub recents_pane: gtk::Box,
        pub separator: gtk::Separator,
        pub dialer_pane: gtk::ScrolledWindow,
        pub dialer: OnceCell<Dialer>,
        pub bt_group: adw::PreferencesGroup,
        pub log_group: gtk::Box,
        pub log_scroller: gtk::ScrolledWindow,
        pub log_list: gtk::ListBox,
        pub log_store: OnceCell<gio::ListStore>,
        pub log_stack: gtk::Stack,
        pub load_spinner: gtk::Spinner,
        pub entries: RefCell<Vec<CallLogEntry>>,
        pub loaded: Cell<bool>,
        pub loading: Cell<bool>,
        pub more: Cell<bool>,
        pub narrow: Cell<bool>,
        pub marking_seen: Cell<bool>,
        pub generation: Cell<u32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CallsView {
        const NAME: &'static str = "TetherCallsView";
        type Type = super::CallsView;
        type ParentType = adw::BreakpointBin;
    }

    impl ObjectImpl for CallsView {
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
    impl WidgetImpl for CallsView {}
    impl BreakpointBinImpl for CallsView {}
}

glib::wrapper! {
    pub struct CallsView(ObjectSubclass<imp::CallsView>)
        @extends adw::BreakpointBin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl CallsView {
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

        // --- Narrow toggle -----------------------------------------------------
        imp.toggle_box.set_orientation(gtk::Orientation::Horizontal);
        imp.toggle_box.add_css_class("linked");
        imp.toggle_box.set_halign(gtk::Align::Center);
        imp.toggle_box.set_margin_top(8);
        imp.toggle_box.set_margin_bottom(4);
        // Translators: switch on the Calls tab that shows the list of recent calls.
        imp.recents_toggle.set_label(&gettext("Recents"));
        // Translators: switch on the Calls tab that shows the dial pad.
        imp.keypad_toggle.set_label(&gettext("Keypad"));
        imp.keypad_toggle.set_group(Some(&imp.recents_toggle));
        imp.recents_toggle.set_active(true);
        for t in [&imp.recents_toggle, &imp.keypad_toggle] {
            t.set_width_request(110);
            imp.toggle_box.append(t);
        }
        // Group members are deactivated before the new one becomes active:
        // re-layout on the active one's signal.
        for t in [&imp.recents_toggle, &imp.keypad_toggle] {
            let view = self.clone();
            t.connect_toggled(move |t| {
                if t.is_active() {
                    view.update_layout();
                }
            });
        }

        // --- Recents pane --------------------------------------------------------
        imp.recents_pane.set_orientation(gtk::Orientation::Vertical);
        imp.recents_pane.set_hexpand(true);
        imp.recents_pane.set_vexpand(true);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
        content.set_margin_top(18);
        content.set_margin_bottom(24);
        content.set_margin_start(12);
        content.set_margin_end(12);

        imp.bt_group.set_title(&gettext("Call audio"));
        content.append(&imp.bt_group);

        imp.log_group.set_orientation(gtk::Orientation::Vertical);
        imp.log_group.set_spacing(6);
        let header = gtk::Label::new(Some(&gettext("Recent calls")));
        header.add_css_class("heading");
        header.set_xalign(0.0);
        header.set_margin_start(6);
        imp.log_group.append(&header);

        imp.log_list.add_css_class("call-log");
        imp.log_list.add_css_class("boxed-list");
        imp.log_list.set_selection_mode(gtk::SelectionMode::None);
        imp.log_list.set_header_func(|row, before| {
            let date = |r: &gtk::ListBoxRow| {
                r.downcast_ref::<CallLogRow>()
                    .map(|r| r.entry().date_ms)
                    .unwrap_or(0)
            };
            let label = util::day_label(date(row));
            let prev = before.map(|b| util::day_label(date(b)));
            if prev.as_deref() == Some(label.as_str()) {
                row.set_header(gtk::Widget::NONE);
            } else {
                let h = gtk::Label::new(Some(&label));
                h.add_css_class("call-day-header");
                h.set_xalign(0.0);
                row.set_header(Some(&h));
            }
        });
        let view = self.clone();
        imp.log_list.connect_row_activated(move |_, row| {
            if let Some(r) = row.downcast_ref::<CallLogRow>() {
                view.call_back(&r.entry());
            }
        });
        imp.log_group.append(&imp.log_list);

        imp.load_spinner.set_halign(gtk::Align::Center);
        imp.load_spinner.set_margin_top(8);
        imp.load_spinner.set_size_request(24, 24);
        imp.load_spinner.set_visible(false);
        imp.log_group.append(&imp.load_spinner);

        let loading = gtk::Spinner::builder()
            .spinning(true)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Start)
            .margin_top(48)
            .width_request(32)
            .height_request(32)
            .build();
        let empty = adw::StatusPage::builder()
            .icon_name("call-start-symbolic")
            .title(gettext("No calls yet"))
            .description(gettext("Calls made and received on the phone appear here."))
            .build();
        empty.add_css_class("compact");
        imp.log_stack.add_named(&loading, Some("loading"));
        imp.log_stack.add_named(&imp.log_group, Some("list"));
        imp.log_stack.add_named(&empty, Some("empty"));
        imp.log_stack.set_vhomogeneous(false);
        imp.log_stack.set_visible_child_name("loading");
        content.append(&imp.log_stack);

        let clamp = adw::Clamp::builder()
            .maximum_size(720)
            .tightening_threshold(520)
            .child(&content)
            .build();
        imp.log_scroller
            .set_hscrollbar_policy(gtk::PolicyType::Never);
        imp.log_scroller.set_vexpand(true);
        imp.log_scroller.set_child(Some(&clamp));
        imp.recents_pane.append(&imp.log_scroller);

        let adj = imp.log_scroller.vadjustment();
        let view = self.clone();
        adj.connect_value_changed(move |adj| {
            if adj.value() + adj.page_size() >= adj.upper() - LOAD_MORE_THRESHOLD {
                view.load_older();
            }
        });

        // --- Dialer pane -----------------------------------------------------------
        imp.dialer_pane
            .set_hscrollbar_policy(gtk::PolicyType::Never);
        imp.dialer_pane.set_vexpand(true);
        imp.dialer_pane.add_css_class("dialer-pane");

        imp.panes.set_orientation(gtk::Orientation::Horizontal);
        imp.panes.set_vexpand(true);
        imp.panes.append(&imp.recents_pane);
        imp.panes.append(&imp.separator);
        imp.panes.append(&imp.dialer_pane);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&imp.toggle_box);
        root.append(&imp.panes);
        self.set_child(Some(&root));

        let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            NARROW_PX,
            adw::LengthUnit::Px,
        ));
        let view = self.clone();
        bp.connect_apply(move |_| {
            view.imp().narrow.set(true);
            view.update_layout();
        });
        let view = self.clone();
        bp.connect_unapply(move |_| {
            view.imp().narrow.set(false);
            view.update_layout();
        });
        self.add_breakpoint(bp);

        // Relative times ("12 min ago") and day headers age.
        let weak = self.downgrade();
        glib::timeout_add_local(Duration::from_secs(60), move || {
            let Some(view) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let list = &view.imp().log_list;
            let mut i = 0;
            while let Some(row) = list.row_at_index(i) {
                if let Some(r) = row.downcast_ref::<CallLogRow>() {
                    r.refresh_time();
                }
                i += 1;
            }
            list.invalidate_headers();
            glib::ControlFlow::Continue
        });
    }

    fn bind_device(&self, device: &DeviceObject) {
        let imp = self.imp();
        let dialer = Dialer::new(device);
        dialer.set_margin_top(24);
        dialer.set_margin_bottom(24);
        dialer.set_margin_start(18);
        dialer.set_margin_end(18);
        let clamp = adw::Clamp::builder()
            .maximum_size(360)
            .child(&dialer)
            .build();
        imp.dialer_pane.set_child(Some(&clamp));
        // The dialer starts on the SIM a number was last called on.
        let weak = self.downgrade();
        dialer.set_sim_lookup(move |number| {
            let view = weak.upgrade()?;
            let sims = view.device().snapshot().sims;
            let entries = view.imp().entries.borrow();
            sim_for_number(&entries, number, &sims)
        });
        imp.dialer.set(dialer).expect("fresh view");

        imp.bt_group.add(&BtStatusRow::new(device));

        let store = gio::ListStore::new::<CallLogObject>();
        let view = self.clone();
        imp.log_list.bind_model(Some(&store), move |item| {
            let obj = item
                .downcast_ref::<CallLogObject>()
                .expect("call log store holds CallLogObject");
            view.make_row(obj).upcast()
        });
        imp.log_store.set(store).expect("fresh view");

        let weak = self.downgrade();
        let id = device.connect_notify_local(None, move |_, pspec| {
            let Some(v) = weak.upgrade() else { return };
            match pspec.name() {
                "missed-calls" => v.maybe_mark_seen(),
                "connected" | "status-line" | "can-dial" => {
                    v.update_layout();
                    if v.device().connected() && !v.imp().loaded.get() && v.is_mapped() {
                        v.load_first_page();
                    }
                }
                _ => {}
            }
        });
        imp.handlers.borrow_mut().push(id);
        let weak = self.downgrade();
        let id = device.connect_call_log_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                if v.imp().loaded.get() {
                    v.refresh_newest();
                }
            }
        });
        imp.handlers.borrow_mut().push(id);
        self.update_layout();
    }

    fn make_row(&self, obj: &CallLogObject) -> CallLogRow {
        let dev = self.device();
        let snap = dev.snapshot();
        let caps = dev.call_caps();
        let row = CallLogRow::new(
            obj,
            &snap.sims,
            caps.dial,
            snap.paired && snap.has_capability("messages"),
        );
        let view = self.clone();
        let entry = obj.entry();
        row.call_button()
            .connect_clicked(move |_| view.call_back(&entry));
        let view = self.clone();
        let number = obj.entry().number;
        row.message_button().connect_clicked(move |_| {
            TetherApplication::default().message_number(&view.device(), &number);
        });
        row
    }

    /// Show/hide panes for the capabilities and the current width.
    fn update_layout(&self) {
        let imp = self.imp();
        let caps = self.device().call_caps();
        let narrow = imp.narrow.get();
        let both = caps.dial && caps.log;
        imp.toggle_box.set_visible(narrow && both);
        imp.bt_group.set_visible(caps.bluetooth);
        imp.log_stack.set_visible(caps.log);
        let show_keypad = imp.keypad_toggle.is_active();
        let (recents, dialer) = match (caps.dial, caps.log || caps.bluetooth) {
            (false, _) => (true, false),
            (true, false) => (false, true),
            (true, true) if !narrow => (true, true),
            (true, true) if !caps.log => (true, true),
            (true, true) => (!show_keypad, show_keypad),
        };
        imp.recents_pane.set_visible(recents);
        imp.dialer_pane.set_visible(dialer);
        imp.separator.set_visible(recents && dialer && !narrow);
        if narrow {
            imp.dialer_pane.set_hexpand(true);
            imp.dialer_pane.set_width_request(-1);
            imp.panes.set_orientation(if recents && dialer {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            });
        } else {
            imp.panes.set_orientation(gtk::Orientation::Horizontal);
            imp.dialer_pane.set_hexpand(!recents);
            imp.dialer_pane.set_width_request(360);
        }
        imp.dialer_pane
            .set_propagate_natural_height(narrow && recents && dialer);
    }

    /// The tab became visible (or the window regained focus while it is).
    pub fn shown(&self) {
        if !self.imp().loaded.get() {
            self.load_first_page();
        }
        self.maybe_mark_seen();
    }

    /// Jump to the dialer, optionally pre-filled.
    pub fn show_dialer(&self, number: Option<&str>) {
        let imp = self.imp();
        imp.keypad_toggle.set_active(true);
        self.update_layout();
        if let Some(d) = imp.dialer.get() {
            if let Some(n) = number {
                d.set_number(n);
            } else {
                d.focus();
            }
        }
    }

    fn is_visible_to_user(&self) -> bool {
        self.is_mapped()
            && self
                .root()
                .and_downcast::<gtk::Window>()
                .is_some_and(|w| w.is_active())
    }

    fn maybe_mark_seen(&self) {
        let imp = self.imp();
        let dev = self.device();
        if dev.missed_calls() == 0 || imp.marking_seen.get() || !self.is_visible_to_user() {
            return;
        }
        imp.marking_seen.set(true);
        let backend = TetherApplication::default().backend();
        let view = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.mark_calls_seen(&dev.id()).await {
                warn!(device = %dev.id(), "MarkCallsSeen failed: {e}");
            }
            view.imp().marking_seen.set(false);
        });
    }

    // ------------------------------------------------------------------
    // Call log paging
    // ------------------------------------------------------------------

    fn load_first_page(&self) {
        let imp = self.imp();
        let dev = self.device();
        if !dev.call_caps().log || imp.loading.get() {
            return;
        }
        imp.loading.set(true);
        let gen = imp.generation.get().wrapping_add(1);
        imp.generation.set(gen);
        let backend = TetherApplication::default().backend();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let res = backend.get_call_log(&dev.id(), 0, PAGE).await;
            let imp = view.imp();
            imp.loading.set(false);
            if imp.generation.get() != gen {
                return;
            }
            match res {
                Ok(page) => {
                    imp.loaded.set(true);
                    imp.more.set(page.len() as u32 >= PAGE);
                    view.apply_page(page);
                    view.fill_viewport();
                }
                Err(e) => {
                    warn!(device = %dev.id(), "GetCallLog failed: {e}");
                    imp.log_stack.set_visible_child_name("empty");
                }
            }
        });
    }

    /// `CallLogChanged`: merge the newest page (older pages stay).
    fn refresh_newest(&self) {
        let dev = self.device();
        let backend = TetherApplication::default().backend();
        let view = self.clone();
        glib::spawn_future_local(async move {
            match backend.get_call_log(&dev.id(), 0, PAGE).await {
                Ok(page) => {
                    view.apply_page(page);
                }
                Err(e) => warn!(device = %dev.id(), "GetCallLog failed: {e}"),
            }
        });
    }

    fn load_older(&self) {
        let imp = self.imp();
        if !imp.loaded.get() || !imp.more.get() || imp.loading.get() {
            return;
        }
        let before = next_page_before(&imp.entries.borrow());
        if before == 0 {
            imp.more.set(false);
            return;
        }
        imp.loading.set(true);
        imp.load_spinner.set_visible(true);
        imp.load_spinner.set_spinning(true);
        let gen = imp.generation.get();
        let dev = self.device();
        let backend = TetherApplication::default().backend();
        let view = self.clone();
        glib::spawn_future_local(async move {
            let res = backend.get_call_log(&dev.id(), before, PAGE).await;
            let imp = view.imp();
            imp.loading.set(false);
            imp.load_spinner.set_spinning(false);
            imp.load_spinner.set_visible(false);
            if imp.generation.get() != gen {
                return;
            }
            match res {
                Ok(page) => {
                    let full = page.len() as u32 >= PAGE;
                    let added = view.apply_page(page);
                    // `before_ms` is inclusive: a page of nothing but
                    // boundary duplicates means we reached the end.
                    imp.more.set(full && added > 0);
                    view.fill_viewport();
                }
                Err(e) => {
                    warn!(device = %dev.id(), "GetCallLog(before) failed: {e}");
                    imp.more.set(false);
                }
            }
        });
    }

    /// Merge a page into the held entries and the list store; returns new ids.
    fn apply_page(&self, page: Vec<CallLogEntry>) -> usize {
        let imp = self.imp();
        let added = {
            let mut entries = imp.entries.borrow_mut();
            let added = merge_call_log(&mut entries, page);
            if let Some(store) = imp.log_store.get() {
                reconcile_call_log(store, &entries);
            }
            added
        };
        // More of the log is known: the number in the dialer may have a SIM now.
        if let Some(d) = imp.dialer.get() {
            d.preselect_sim();
        }
        imp.log_list.invalidate_headers();
        imp.log_stack
            .set_visible_child_name(if imp.entries.borrow().is_empty() {
                "empty"
            } else {
                "list"
            });
        added
    }

    /// Keep paging while the list does not fill the viewport yet.
    fn fill_viewport(&self) {
        let view = self.clone();
        glib::idle_add_local_once(move || {
            let adj = view.imp().log_scroller.vadjustment();
            if adj.upper() <= adj.page_size() + LOAD_MORE_THRESHOLD {
                view.load_older();
            }
        });
    }

    fn call_back(&self, entry: &CallLogEntry) {
        if entry.number.is_empty() {
            return;
        }
        let dev = self.device();
        if !dev.call_caps().dial {
            return;
        }
        TetherApplication::default().dial(&dev, &entry.number, entry.sub_id, |_| {});
    }
}
