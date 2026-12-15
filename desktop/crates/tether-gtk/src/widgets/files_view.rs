// SPDX-License-Identifier: GPL-3.0-or-later
//! Files tab: "Send files…" and the transfer list with live progress.

use std::cell::{OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::dialogs::image_viewer;
use crate::i18n::{gettext, gettext_f};
use crate::models::{DeviceObject, TransferObject};
use crate::widgets::TransferRow;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FilesView {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub send_button: gtk::Button,
        pub folder_button: gtk::Button,
        pub list: gtk::ListBox,
        pub hint: gtk::Label,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FilesView {
        const NAME: &'static str = "TetherFilesView";
        type Type = super::FilesView;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for FilesView {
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
    impl WidgetImpl for FilesView {}
    impl BinImpl for FilesView {}
}

glib::wrapper! {
    pub struct FilesView(ObjectSubclass<imp::FilesView>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FilesView {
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
        let toolbar_view = adw::ToolbarView::new();

        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        toolbar.set_margin_start(10);
        toolbar.set_margin_end(10);
        toolbar.set_margin_top(6);
        toolbar.set_margin_bottom(6);
        let send_content = adw::ButtonContent::builder()
            .icon_name("document-send-symbolic")
            .label(gettext("Send files…"))
            .build();
        imp.send_button.set_child(Some(&send_content));
        imp.send_button.add_css_class("suggested-action");
        imp.send_button
            .set_tooltip_text(Some(&gettext("Choose files to send to the phone")));
        let view = self.clone();
        imp.send_button.connect_clicked(move |_| {
            TetherApplication::default().pick_and_send_files(&view.device());
        });
        toolbar.append(&imp.send_button);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        toolbar.append(&spacer);
        imp.folder_button.set_icon_name("folder-download-symbolic");
        imp.folder_button.add_css_class("flat");
        imp.folder_button
            .set_tooltip_text(Some(&gettext("Open the download folder")));
        imp.folder_button.connect_clicked(|_| {
            if let Some(info) = TetherApplication::default().daemon_info() {
                if !info.download_dir.is_empty() {
                    let dir = shellexpand_home(&info.download_dir);
                    let _ = std::fs::create_dir_all(&dir);
                    image_viewer::open_with_default_app(&dir);
                }
            }
        });
        toolbar.append(&imp.folder_button);
        toolbar_view.add_top_bar(&toolbar);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        root.set_margin_top(12);
        root.set_margin_bottom(24);
        root.set_margin_start(12);
        root.set_margin_end(12);
        imp.hint.set_wrap(true);
        imp.hint.set_xalign(0.0);
        imp.hint.add_css_class("dim-label");
        imp.hint.add_css_class("caption");
        root.append(&imp.hint);

        imp.list.add_css_class("boxed-list");
        imp.list.set_selection_mode(gtk::SelectionMode::None);
        let placeholder = adw::StatusPage::builder()
            .icon_name("folder-symbolic")
            .title(gettext("No transfers yet"))
            .description(gettext("Drop files anywhere on this device's page, use “Send files…”, or share something to Tether from the phone."))
            .build();
        placeholder.add_css_class("compact");
        imp.list.set_placeholder(Some(&placeholder));
        root.append(&imp.list);

        let clamp = adw::Clamp::builder()
            .maximum_size(760)
            .tightening_threshold(560)
            .child(&root)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&clamp)
            .vexpand(true)
            .build();
        toolbar_view.set_content(Some(&scroller));
        self.set_child(Some(&toolbar_view));
    }

    fn bind_device(&self, device: &DeviceObject) {
        let imp = self.imp();
        let dev = device.clone();
        imp.list.bind_model(Some(device.transfers()), move |item| {
            let t = item
                .downcast_ref::<TransferObject>()
                .expect("transfer store holds TransferObject");
            TransferRow::new(&dev, t).upcast()
        });
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_connected_notify(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.refresh();
                }
            }));
        self.refresh();
    }

    fn refresh(&self) {
        let imp = self.imp();
        let dev = self.device();
        let ok = dev.connected() && dev.has_capability("files");
        imp.send_button.set_sensitive(ok);
        let download_dir = TetherApplication::default()
            .daemon_info()
            .map(|i| i.download_dir)
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "~/Downloads/Tether".to_owned());
        imp.hint.set_text(&if ok {
            // Translators: {device} is the name of the phone, {folder} a
            // folder on this computer.
            gettext_f(
                "Drop files anywhere on this page to send them to {device}. Files from the phone are saved to {folder}.",
                &[("device", &dev.name()), ("folder", &download_dir)],
            )
        } else {
            // Translators: {device} is the name of the phone, {folder} a
            // folder on this computer.
            gettext_f(
                "Connect {device} to send files. Received files are saved to {folder}.",
                &[("device", &dev.name()), ("folder", &download_dir)],
            )
        });
    }
}

/// Expand a leading `~` so paths from the daemon config open correctly.
fn shellexpand_home(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return format!("{}/{rest}", home.to_string_lossy());
        }
    }
    path.to_owned()
}
