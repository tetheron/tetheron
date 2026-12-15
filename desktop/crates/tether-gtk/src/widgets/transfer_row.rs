// SPDX-License-Identifier: GPL-3.0-or-later
//! One file transfer in the Files tab: direction icon, name(s), size and
//! state, live progress bar, Cancel / Open folder.

use std::cell::{OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use crate::application::TetherApplication;
use crate::backend::{TransferDirection, TransferState};
use crate::dialogs::image_viewer;
use crate::i18n::{gettext, gettext_f};
use crate::models::{DeviceObject, TransferObject};
use crate::util;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TransferRow {
        pub transfer: OnceCell<TransferObject>,
        pub device: OnceCell<DeviceObject>,
        pub handler: RefCell<Option<glib::SignalHandlerId>>,
        pub icon: gtk::Image,
        pub title: gtk::Label,
        pub subtitle: gtk::Label,
        pub progress: gtk::ProgressBar,
        pub cancel: gtk::Button,
        pub open: gtk::Button,
        pub state_icon: gtk::Image,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TransferRow {
        const NAME: &'static str = "TetherTransferRow";
        type Type = super::TransferRow;
        type ParentType = gtk::ListBoxRow;
    }

    impl ObjectImpl for TransferRow {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build_ui();
        }

        fn dispose(&self) {
            if let (Some(t), Some(id)) = (self.transfer.get(), self.handler.take()) {
                t.disconnect(id);
            }
        }
    }
    impl WidgetImpl for TransferRow {}
    impl ListBoxRowImpl for TransferRow {}
}

glib::wrapper! {
    pub struct TransferRow(ObjectSubclass<imp::TransferRow>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl TransferRow {
    pub fn new(device: &DeviceObject, transfer: &TransferObject) -> Self {
        let row: Self = glib::Object::new();
        row.imp().device.set(device.clone()).expect("fresh row");
        row.imp().transfer.set(transfer.clone()).expect("fresh row");
        let weak = row.downgrade();
        let id = transfer.connect_revision_notify(move |_| {
            if let Some(r) = weak.upgrade() {
                r.refresh();
            }
        });
        *row.imp().handler.borrow_mut() = Some(id);
        row.refresh();
        row
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.set_activatable(false);
        self.set_selectable(false);
        let outer = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        outer.set_margin_top(10);
        outer.set_margin_bottom(10);
        outer.set_margin_start(12);
        outer.set_margin_end(8);

        imp.icon.set_pixel_size(32);
        imp.icon.set_valign(gtk::Align::Center);
        imp.icon.add_css_class("dim-label");
        outer.append(&imp.icon);

        let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
        texts.set_hexpand(true);
        texts.set_valign(gtk::Align::Center);
        imp.title.set_xalign(0.0);
        imp.title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        imp.title.add_css_class("heading");
        texts.append(&imp.title);
        imp.subtitle.set_xalign(0.0);
        imp.subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.subtitle.add_css_class("dim-label");
        imp.subtitle.add_css_class("caption");
        texts.append(&imp.subtitle);
        imp.progress.set_valign(gtk::Align::Center);
        imp.progress.set_hexpand(true);
        texts.append(&imp.progress);
        outer.append(&texts);

        imp.state_icon.set_pixel_size(16);
        imp.state_icon.set_valign(gtk::Align::Center);
        outer.append(&imp.state_icon);

        imp.cancel.set_icon_name("process-stop-symbolic");
        imp.cancel.add_css_class("flat");
        imp.cancel.add_css_class("circular");
        imp.cancel.set_valign(gtk::Align::Center);
        imp.cancel
            .set_tooltip_text(Some(&gettext("Cancel transfer")));
        let row = self.clone();
        imp.cancel.connect_clicked(move |_| row.cancel());
        outer.append(&imp.cancel);

        imp.open.set_icon_name("folder-open-symbolic");
        imp.open.add_css_class("flat");
        imp.open.add_css_class("circular");
        imp.open.set_valign(gtk::Align::Center);
        imp.open.set_tooltip_text(Some(&gettext("Show in folder")));
        let row = self.clone();
        imp.open.connect_clicked(move |_| row.open_folder());
        outer.append(&imp.open);

        self.set_child(Some(&outer));
    }

    fn refresh(&self) {
        let imp = self.imp();
        let Some(obj) = imp.transfer.get() else {
            return;
        };
        let t = obj.transfer();
        imp.icon.set_icon_name(Some(match t.direction {
            TransferDirection::In => "folder-download-symbolic",
            TransferDirection::Out => "document-send-symbolic",
        }));
        imp.title.set_text(&t.title());
        let names = if t.files.len() > 1 {
            format!(
                " · {}",
                t.files
                    .iter()
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            String::new()
        };
        let done = util::format_size(t.bytes_done);
        let total = util::format_size(t.bytes_total);
        let mut subtitle = match t.state {
            TransferState::Running | TransferState::Accepted => match t.direction {
                // Translators: a file transfer in progress; {done} and
                // {total} are sizes such as "1.2 MB".
                TransferDirection::In => gettext_f(
                    "Receiving · {done} of {total}",
                    &[("done", &done), ("total", &total)],
                ),
                // Translators: a file transfer in progress; {done} and
                // {total} are sizes such as "1.2 MB".
                TransferDirection::Out => gettext_f(
                    "Sending · {done} of {total}",
                    &[("done", &done), ("total", &total)],
                ),
            },
            TransferState::Offered => {
                let mut text = t.state.label();
                text.push_str(" · ");
                text.push_str(&total);
                text
            }
            TransferState::Done => {
                let time = util::relative_time(t.started_ms);
                match t.direction {
                    // Translators: a finished file transfer; {size} is a
                    // size such as "1.2 MB", {time} a phrase such as
                    // "5 min ago".
                    TransferDirection::In => gettext_f(
                        "Received · {size} · {time}",
                        &[("size", &total), ("time", &time)],
                    ),
                    // Translators: a finished file transfer; {size} is a
                    // size such as "1.2 MB", {time} a phrase such as
                    // "5 min ago".
                    TransferDirection::Out => gettext_f(
                        "Sent · {size} · {time}",
                        &[("size", &total), ("time", &time)],
                    ),
                }
            }
            TransferState::Failed => {
                if t.error.is_empty() {
                    // Translators: state of a file transfer.
                    gettext("Failed")
                } else {
                    // Translators: state of a file transfer; {error} is
                    // the reason.
                    gettext_f("Failed · {error}", &[("error", &t.error)])
                }
            }
            TransferState::Cancelled | TransferState::Rejected => t.state.label(),
        };
        subtitle.push_str(&names);
        imp.subtitle.set_text(&subtitle);
        let active = t.state.is_active();
        imp.progress.set_visible(active);
        imp.progress.set_fraction(t.fraction());
        imp.cancel.set_visible(active);
        let first_path = t
            .files
            .iter()
            .find(|f| !f.path.is_empty())
            .map(|f| f.path.clone());
        imp.open.set_visible(
            t.state == TransferState::Done
                && t.direction == TransferDirection::In
                && first_path.is_some(),
        );
        imp.state_icon.set_visible(!active);
        imp.state_icon.set_icon_name(Some(match t.state {
            TransferState::Done => "emblem-ok-symbolic",
            TransferState::Failed => "dialog-warning-symbolic",
            _ => "window-close-symbolic",
        }));
        for c in ["error", "success", "dim-label"] {
            imp.state_icon.remove_css_class(c);
        }
        imp.state_icon.add_css_class(match t.state {
            TransferState::Done => "success",
            TransferState::Failed => "error",
            _ => "dim-label",
        });
    }

    fn cancel(&self) {
        let imp = self.imp();
        let (Some(dev), Some(t)) = (imp.device.get(), imp.transfer.get()) else {
            return;
        };
        let backend = TetherApplication::default().backend();
        let (dev_id, tid) = (dev.id(), t.transfer_id());
        imp.cancel.set_sensitive(false);
        let row = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.cancel_transfer(&dev_id, &tid).await {
                // Translators: a file transfer could not be cancelled;
                // {error} is the reason.
                TetherApplication::default()
                    .toast(&gettext_f("Could not cancel: {error}", &[("error", &e)]));
            }
            row.imp().cancel.set_sensitive(true);
        });
    }

    fn open_folder(&self) {
        let Some(t) = self.imp().transfer.get() else {
            return;
        };
        if let Some(path) = t.transfer().files.iter().find(|f| !f.path.is_empty()) {
            image_viewer::open_containing_folder(&path.path);
        }
    }
}
