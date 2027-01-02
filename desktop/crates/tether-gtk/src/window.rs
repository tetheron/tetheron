// SPDX-License-Identifier: GPL-3.0-or-later
//! Main window: `AdwNavigationSplitView` with the device sidebar on the left
//! and one [`DevicePage`] per device on the right (each page brings its own
//! header bar with the Overview / Messages / Photos / Files switcher), plus
//! the "service not running" status page and pairing prompts.

use std::cell::RefCell;
use std::collections::HashMap;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};
use tracing::warn;

use crate::application::TetherApplication;
use crate::backend::pairing::{pair_view, PairView, PairingFailure};
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;
use crate::widgets::{DevicePage, DeviceRow, DeviceTab};

const PAGE_UNAVAILABLE: &str = "unavailable";
const PAGE_SPLIT: &str = "split";
const CONTENT_EMPTY: &str = "empty";

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TetherWindow {
        pub toast_overlay: adw::ToastOverlay,
        /// "Tetheron {version} is available", above everything else.
        pub update_banner: adw::Banner,
        pub main_stack: gtk::Stack,
        pub unavailable_page: adw::StatusPage,
        pub retry_button: gtk::Button,
        pub retry_spinner: gtk::Spinner,
        pub split: adw::NavigationSplitView,
        pub device_list: gtk::ListBox,
        pub content_page: adw::NavigationPage,
        pub content_stack: gtk::Stack,
        pub add_button: gtk::MenuButton,
        pub pages: RefCell<HashMap<String, DevicePage>>,
        /// Open "Pair with …?" prompts keyed by device id, with the SAS they show.
        pub pair_prompts: RefCell<HashMap<String, (String, adw::AlertDialog)>>,
        pub selected: RefCell<Option<String>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TetherWindow {
        const NAME: &'static str = "TetherWindow";
        type Type = super::TetherWindow;
        type ParentType = adw::ApplicationWindow;
    }

    impl ObjectImpl for TetherWindow {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }
    }
    impl WidgetImpl for TetherWindow {}
    impl WindowImpl for TetherWindow {}
    impl ApplicationWindowImpl for TetherWindow {}
    impl AdwApplicationWindowImpl for TetherWindow {}
}

glib::wrapper! {
    pub struct TetherWindow(ObjectSubclass<imp::TetherWindow>)
        @extends adw::ApplicationWindow, gtk::ApplicationWindow, gtk::Window, gtk::Widget,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable,
                    gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}

impl TetherWindow {
    pub fn new(app: &TetherApplication) -> Self {
        glib::Object::builder()
            .property("application", app)
            .property("title", "Tetheron")
            .property("icon-name", crate::config::APP_ID)
            .build()
    }

    fn app(&self) -> TetherApplication {
        TetherApplication::default()
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.set_width_request(360);
        self.set_height_request(400);

        // --- Sidebar -------------------------------------------------------
        let add_menu = gio::Menu::new();
        add_menu.append(Some(&gettext("Show pairing QR…")), Some("app.pairing-qr"));
        add_menu.append(
            Some(&gettext("Add device by address…")),
            Some("app.add-address"),
        );
        imp.add_button.set_icon_name("list-add-symbolic");
        imp.add_button
            .set_tooltip_text(Some(&gettext("Add device")));
        imp.add_button.set_menu_model(Some(&add_menu));

        let primary_menu = gio::Menu::new();
        let section = gio::Menu::new();
        section.append(Some(&gettext("_Preferences")), Some("app.preferences"));
        section.append(Some(&gettext("_About Tetheron")), Some("app.about"));
        primary_menu.append_section(None, &section);
        let quit_section = gio::Menu::new();
        quit_section.append(Some(&gettext("_Quit")), Some("app.quit"));
        primary_menu.append_section(None, &quit_section);
        let primary_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text(gettext("Main menu"))
            .menu_model(&primary_menu)
            .primary(true)
            .build();

        let sidebar_header = adw::HeaderBar::new();
        sidebar_header.pack_end(&primary_button);
        sidebar_header.pack_end(&imp.add_button);

        imp.device_list.add_css_class("navigation-sidebar");
        imp.device_list
            .set_selection_mode(gtk::SelectionMode::Single);
        imp.device_list.set_vexpand(true);
        let app = self.app();
        imp.device_list.bind_model(Some(app.devices()), |item| {
            let dev = item
                .downcast_ref::<DeviceObject>()
                .expect("device list holds DeviceObject");
            DeviceRow::build(dev).upcast()
        });
        let placeholder = adw::StatusPage::builder()
            .icon_name("phone-symbolic")
            .title(gettext("No devices yet"))
            .description(gettext("Install Tetheron on your phone and scan the pairing QR, or wait for a phone on this network to appear here."))
            .build();
        placeholder.add_css_class("compact");
        let qr_button = gtk::Button::builder()
            .label(gettext("Show pairing QR…"))
            .action_name("app.pairing-qr")
            .halign(gtk::Align::Center)
            .build();
        qr_button.add_css_class("pill");
        qr_button.add_css_class("suggested-action");
        placeholder.set_child(Some(&qr_button));
        imp.device_list.set_placeholder(Some(&placeholder));

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&imp.device_list)
            .vexpand(true)
            .build();
        let sidebar_view = adw::ToolbarView::new();
        sidebar_view.add_top_bar(&sidebar_header);
        sidebar_view.set_content(Some(&scroller));
        let sidebar_page = adw::NavigationPage::builder()
            .title("Tetheron")
            .child(&sidebar_view)
            .build();

        // --- Content -------------------------------------------------------
        // Every device page carries its own header bar (with the tab switcher);
        // the empty state has a plain one.
        let empty_header = adw::HeaderBar::new();
        let empty = adw::StatusPage::builder()
            .icon_name("org.tether.Tether-symbolic")
            .title(gettext("Select a device"))
            .description(gettext(
                "Pick a phone or tablet in the sidebar to see its messages, photos, files and notifications.",
            ))
            .build();
        let empty_view = adw::ToolbarView::new();
        empty_view.add_top_bar(&empty_header);
        empty_view.set_content(Some(&empty));
        imp.content_stack
            .add_named(&empty_view, Some(CONTENT_EMPTY));
        imp.content_stack
            .set_transition_type(gtk::StackTransitionType::Crossfade);
        imp.content_stack.set_vexpand(true);
        imp.content_page.set_title("Tetheron");
        imp.content_page.set_child(Some(&imp.content_stack));

        imp.split.set_sidebar(Some(&sidebar_page));
        imp.split.set_content(Some(&imp.content_page));
        imp.split.set_min_sidebar_width(220.0);
        imp.split.set_max_sidebar_width(300.0);
        imp.split.set_sidebar_width_fraction(0.25);

        // --- Service unavailable page --------------------------------------
        imp.unavailable_page
            .set_icon_name(Some("network-offline-symbolic"));
        imp.unavailable_page
            .set_title(&gettext("Tetheron service is not running"));
        imp.unavailable_page.set_description(Some(&gettext(
            "The background service (tetherd) keeps the connection to your phone. \
             Start it to see your devices.",
        )));
        let retry_content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        retry_content.set_halign(gtk::Align::Center);
        imp.retry_spinner.set_visible(false);
        retry_content.append(&imp.retry_spinner);
        retry_content.append(&gtk::Label::new(Some(&gettext("Start service"))));
        imp.retry_button.set_child(Some(&retry_content));
        imp.retry_button.set_action_name(Some("app.retry-service"));
        imp.retry_button.set_halign(gtk::Align::Center);
        imp.retry_button.add_css_class("pill");
        imp.retry_button.add_css_class("suggested-action");
        let unavailable_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
        unavailable_box.set_halign(gtk::Align::Center);
        unavailable_box.append(&imp.retry_button);
        // Translators: below the "Start service" button; {command} is the
        // command that the button runs.
        let hint = gtk::Label::new(Some(&gettext_f(
            "Runs: {command}",
            &[("command", &"systemctl --user start tetherd")],
        )));
        hint.add_css_class("dim-label");
        hint.add_css_class("caption");
        unavailable_box.append(&hint);
        imp.unavailable_page.set_child(Some(&unavailable_box));
        let unavailable_header = adw::HeaderBar::new();
        let unavailable_menu = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&primary_menu)
            .primary(true)
            .build();
        unavailable_header.pack_end(&unavailable_menu);
        let unavailable_view = adw::ToolbarView::new();
        unavailable_view.add_top_bar(&unavailable_header);
        unavailable_view.set_content(Some(&imp.unavailable_page));

        imp.main_stack
            .add_named(&unavailable_view, Some(PAGE_UNAVAILABLE));
        imp.main_stack.add_named(&imp.split, Some(PAGE_SPLIT));
        imp.main_stack
            .set_transition_type(gtk::StackTransitionType::Crossfade);
        imp.toast_overlay.set_child(Some(&imp.main_stack));
        imp.toast_overlay.set_vexpand(true);

        // --- Update banner -------------------------------------------------
        // Translators: button of the banner that announces a newer Tetheron;
        // opens the web page of that release.
        imp.update_banner
            .set_button_label(Some(&gettext("Release notes")));
        let win = self.clone();
        imp.update_banner
            .connect_button_clicked(move |_| win.open_release_page());
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&imp.update_banner);
        root.append(&imp.toast_overlay);
        self.set_content(Some(&root));
        self.refresh_update_banner();

        // Collapse the split view below 700 px.
        let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            700.0,
            adw::LengthUnit::Px,
        ));
        bp.add_setter(&imp.split, "collapsed", Some(&true.to_value()));
        self.add_breakpoint(bp);

        // --- Behaviour -----------------------------------------------------
        let win = self.clone();
        imp.device_list.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            let app = win.app();
            let Some(dev) = app
                .devices()
                .item(row.index() as u32)
                .and_downcast::<DeviceObject>()
            else {
                return;
            };
            win.show_device(&dev);
            win.imp().split.set_show_content(true);
        });

        let win = self.clone();
        app.devices().connect_items_changed(move |store, _, _, _| {
            let imp = win.imp();
            let selected = imp.selected.borrow().clone();
            let still_there = selected
                .as_ref()
                .is_some_and(|id| win.app().device_by_id(id).is_some());
            if !still_there {
                imp.selected.borrow_mut().take();
                imp.content_stack.set_visible_child_name(CONTENT_EMPTY);
                imp.content_page.set_title("Tetheron");
                if !imp.split.is_collapsed() {
                    if let Some(first) = store.item(0).and_downcast::<DeviceObject>() {
                        win.select_device(&first);
                    }
                }
            }
        });

        // Threads are marked read when they are viewed while focused.
        let win = self.clone();
        self.connect_is_active_notify(move |w| {
            if w.is_active() {
                if let Some(page) = win.selected_page() {
                    page.window_focused();
                }
            }
        });
    }

    /// Switch between the "service not running" page and the device UI.
    pub fn set_daemon_available(&self, available: bool) {
        let imp = self.imp();
        imp.main_stack.set_visible_child_name(if available {
            PAGE_SPLIT
        } else {
            PAGE_UNAVAILABLE
        });
        imp.add_button.set_sensitive(available);
        self.refresh_update_banner();
        if !available {
            for (_, (_, dialog)) in imp.pair_prompts.borrow_mut().drain() {
                dialog.close();
            }
        } else if imp.selected.borrow().is_none() && !imp.split.is_collapsed() {
            if let Some(first) = self.app().devices().item(0).and_downcast::<DeviceObject>() {
                self.select_device(&first);
            }
        }
    }

    /// Show the update banner while the daemon knows a newer Tetheron
    /// (`UpdateAvailable`), hide it otherwise.
    pub fn refresh_update_banner(&self) {
        let banner = &self.imp().update_banner;
        let version = self
            .app()
            .daemon_info()
            .map(|i| i.update_available)
            .unwrap_or_default();
        if !version.is_empty() {
            // Translators: {version} is a version number such as 0.7.0.
            banner.set_title(&gettext_f(
                "Tetheron {version} is available",
                &[("version", &version)],
            ));
        }
        banner.set_revealed(!version.is_empty());
    }

    /// The banner's button: open the release page in the browser. Only a
    /// page of the Tetheron repository is opened.
    fn open_release_page(&self) {
        let url = self
            .app()
            .daemon_info()
            .map(|i| i.update_url)
            .unwrap_or_default();
        if !is_release_page(&url) {
            warn!(
                url,
                "not opening an update URL outside the Tetheron repository"
            );
            return;
        }
        let launcher = gtk::UriLauncher::new(&url);
        let win = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = launcher.launch_future(Some(&win)).await {
                warn!(url, "cannot open the release page: {e}");
                win.toast(&gettext_f(
                    "Could not open {url}: {error}",
                    &[("url", &url), ("error", &e)],
                ));
            }
        });
    }

    pub fn set_retrying(&self, retrying: bool) {
        let imp = self.imp();
        imp.retry_spinner.set_visible(retrying);
        imp.retry_spinner.set_spinning(retrying);
        imp.retry_button.set_sensitive(!retrying);
    }

    /// Called once the backend object exists.
    pub fn backend_ready(&self) {
        self.imp()
            .add_button
            .set_sensitive(self.app().daemon_available());
    }

    pub fn toast(&self, text: &str) {
        let toast = adw::Toast::builder().title(text).timeout(4).build();
        self.imp().toast_overlay.add_toast(toast);
    }

    /// Show a prebuilt toast (e.g. with a button).
    pub fn add_toast(&self, toast: adw::Toast) {
        self.imp().toast_overlay.add_toast(toast);
    }

    fn page_for(&self, dev: &DeviceObject) -> DevicePage {
        let imp = self.imp();
        let id = dev.id();
        let cached = imp.pages.borrow().get(&id).cloned();
        if let Some(p) = cached {
            if p.device_object() == *dev {
                return p;
            }
            // The app rebuilt its device objects (e.g. the daemon restarted); the
            // cached page is bound to an orphaned object and would never update.
            imp.content_stack.remove(&p);
            imp.pages.borrow_mut().remove(&id);
        }
        let page = DevicePage::new(dev);
        imp.content_stack.add_named(&page, Some(&id));
        imp.pages.borrow_mut().insert(id, page.clone());
        page
    }

    fn selected_page(&self) -> Option<DevicePage> {
        let imp = self.imp();
        let id = imp.selected.borrow().clone()?;
        imp.pages.borrow().get(&id).cloned()
    }

    fn show_device(&self, dev: &DeviceObject) {
        let imp = self.imp();
        let page = self.page_for(dev);
        imp.content_stack.set_visible_child(&page);
        imp.content_page.set_title(&dev.name());
        *imp.selected.borrow_mut() = Some(dev.id());
        page.shown();
    }

    /// Select a device in the sidebar (and show its page).
    pub fn select_device(&self, dev: &DeviceObject) {
        let imp = self.imp();
        let app = self.app();
        let store = app.devices();
        let Some(index) = (0..store.n_items()).find(|i| {
            store
                .item(*i)
                .and_downcast::<DeviceObject>()
                .is_some_and(|d| d.id() == dev.id())
        }) else {
            return;
        };
        if let Some(row) = imp.device_list.row_at_index(index as i32) {
            if row.is_selected() {
                self.show_device(dev);
                imp.split.set_show_content(true);
            } else {
                imp.device_list.select_row(Some(&row));
            }
        }
    }

    /// Bring up the reply box for a notification (from `ReplyRequested` or the tray).
    pub fn focus_reply(&self, dev: &DeviceObject, key: &str) {
        self.select_device(dev);
        let page = self.page_for(dev);
        page.show_tab(DeviceTab::Overview);
        let key = key.to_owned();
        // The row may not be realised yet; defer one main-loop iteration.
        glib::idle_add_local_once(move || {
            if !page.focus_reply(&key) {
                warn!(key, "ReplyRequested for a notification that is not listed");
            }
        });
    }

    /// Show a device's Messages tab with `thread_id` open and the composer focused.
    pub fn open_thread(&self, dev: &DeviceObject, thread_id: &str) {
        self.select_device(dev);
        let page = self.page_for(dev);
        page.open_thread(thread_id);
    }

    /// Show a device's Messages tab.
    pub fn show_messages_tab(&self, dev: &DeviceObject) {
        self.select_device(dev);
        self.page_for(dev).show_tab(DeviceTab::Messages);
    }

    /// Show a device's Calls tab, optionally with `number` in the dialer.
    pub fn show_calls_tab(&self, dev: &DeviceObject, number: Option<&str>) {
        self.select_device(dev);
        let page = self.page_for(dev);
        page.show_calls(number);
    }

    /// Start a new message to `number` in the device's Messages tab.
    pub fn compose_to(&self, dev: &DeviceObject, number: &str) {
        self.select_device(dev);
        self.page_for(dev).compose_to(number);
    }

    /// Show a device's Files tab.
    pub fn show_files_tab(&self, dev: &DeviceObject) {
        self.select_device(dev);
        self.page_for(dev).show_tab(DeviceTab::Files);
    }

    /// The thread the user is currently looking at for `dev`, if the window
    /// is focused and that page/tab is visible (used to decide whether an
    /// incoming message counts as unread).
    pub fn visible_thread(&self, dev: &DeviceObject) -> Option<String> {
        if !self.is_active() || !self.is_visible() {
            return None;
        }
        let imp = self.imp();
        if imp.selected.borrow().as_deref() != Some(dev.id().as_str()) {
            return None;
        }
        let page = imp.pages.borrow().get(&dev.id()).cloned()?;
        page.visible_thread()
    }

    /// Re-evaluate pairing prompts and the header title for a device.
    pub fn device_changed(&self, dev: &DeviceObject) {
        let imp = self.imp();
        let is_selected = imp.selected.borrow().as_deref() == Some(dev.id().as_str());
        if is_selected {
            imp.content_page.set_title(&dev.name());
            // Re-show so a page bound to a stale object gets replaced.
            self.show_device(dev);
        }
        // The prompt opens only once the code is known. While the phone has
        // asked and its reveal is still on the way (ADR-0020), the Overview
        // tab shows a waiting card and there is nothing to compare yet.
        let view = pair_view(dev.pair_state_enum(), &dev.pairing_sas());
        let id = dev.id();
        let open = imp.pair_prompts.borrow().get(&id).map(|(s, _)| s.clone());
        match (view, open) {
            (
                PairView::Compare {
                    sas,
                    requested_by_peer: true,
                },
                shown,
            ) => {
                if shown.as_deref() != Some(sas.as_str()) {
                    if let Some((_, old)) = imp.pair_prompts.borrow_mut().remove(&id) {
                        old.close();
                    }
                    self.show_pair_prompt(dev, &sas);
                }
            }
            (_, Some(_)) => {
                if let Some((_, old)) = imp.pair_prompts.borrow_mut().remove(&id) {
                    old.close();
                }
            }
            _ => {}
        }
    }

    pub fn device_removed(&self, id: &str) {
        let imp = self.imp();
        if let Some((_, d)) = imp.pair_prompts.borrow_mut().remove(id) {
            d.close();
        }
        if let Some(page) = imp.pages.borrow_mut().remove(id) {
            imp.content_stack.remove(&page);
        }
    }

    /// A pairing that did not finish, with advice that is too long for a
    /// toast, and the QR code as the way out where it helps.
    pub fn show_pairing_failure(&self, failure: &PairingFailure) {
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Pairing did not finish"))
            .body(&failure.text)
            .close_response("close")
            .default_response("close")
            .build();
        dialog.add_response("close", &gettext("Close"));
        if failure.offer_qr {
            dialog.add_response("qr", &gettext("Show QR Code"));
            dialog.set_response_appearance("qr", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("qr"));
            let app = self.app();
            dialog.connect_response(Some("qr"), move |_, _| app.show_pairing_qr());
        }
        dialog.present(Some(self));
    }

    fn show_pair_prompt(&self, dev: &DeviceObject, sas: &str) {
        let name = dev.name();
        let dialog = adw::AlertDialog::builder()
            // Translators: {device} is the name of a phone.
            .heading(gettext_f("Pair with {device}?", &[("device", &name)]))
            // Translators: {device} is the name of a phone. "Codes match" and
            // "Reject" are the buttons of this dialog: use their translations.
            .body(gettext_f(
                "Compare these six digits with the code on {device}. If they are the same, choose Codes match on both devices. If they differ, choose Reject.",
                &[("device", &name)],
            ))
            .close_response("cancel")
            .default_response("confirm")
            .build();
        let code = gtk::Label::new(Some(sas));
        code.add_css_class("sas-code");
        code.set_selectable(true);
        code.set_halign(gtk::Align::Center);
        dialog.set_extra_child(Some(&code));
        // Translators: button of the "Pair with …?" dialog: decide later.
        dialog.add_response("cancel", &gettext("Later"));
        // Translators: button of the "Pair with …?" dialog: refuse the pairing.
        dialog.add_response("reject", &gettext("Reject"));
        // Translators: button of the "Pair with …?" dialog: the two devices
        // show the same code.
        dialog.add_response("confirm", &gettext("Codes match"));
        dialog.set_response_appearance("reject", adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("confirm", adw::ResponseAppearance::Suggested);

        let app = self.app();
        let device_id = dev.id();
        let win = self.clone();
        dialog.connect_response(None, move |_, response| {
            let backend = app.backend();
            let id = device_id.clone();
            let win = win.clone();
            win.imp().pair_prompts.borrow_mut().remove(&id);
            match response {
                "confirm" => {
                    glib::spawn_future_local(async move {
                        if let Err(e) = backend.confirm_pair(&id).await {
                            win.toast(&gettext_f(
                                "Could not confirm pairing: {error}",
                                &[("error", &e)],
                            ));
                        }
                    });
                }
                "reject" => {
                    glib::spawn_future_local(async move {
                        if let Err(e) = backend.reject_pair(&id).await {
                            win.toast(&gettext_f(
                                "Could not reject pairing: {error}",
                                &[("error", &e)],
                            ));
                        }
                    });
                }
                _ => {}
            }
        });
        self.imp()
            .pair_prompts
            .borrow_mut()
            .insert(dev.id(), (sas.to_owned(), dialog.clone()));
        dialog.present(Some(self));
    }
}

/// The repository whose release pages the update banner may open.
const RELEASE_PAGE_PREFIX: &str = "https://github.com/tetheron/tetheron/";

/// Is `url` (the daemon's `UpdateUrl`) a page of the Tetheron repository?
fn is_release_page(url: &str) -> bool {
    url.starts_with(RELEASE_PAGE_PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pages_of_the_repository_are_release_pages() {
        assert!(is_release_page(
            "https://github.com/tetheron/tetheron/releases/tag/v0.7.0"
        ));
        assert!(is_release_page(
            "https://github.com/tetheron/tetheron/releases/latest"
        ));
        assert!(!is_release_page(""));
        assert!(!is_release_page("http://github.com/tetheron/tetheron/"));
        assert!(!is_release_page("https://github.com/tetheron/tetheron"));
        assert!(!is_release_page(
            "https://github.com/tetheron/tetheron.evil.example/"
        ));
        assert!(!is_release_page("https://github.com/someone/tetheron/"));
        assert!(!is_release_page("file:///etc/passwd"));
    }
}
