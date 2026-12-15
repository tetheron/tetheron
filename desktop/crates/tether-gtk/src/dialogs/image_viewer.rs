// SPDX-License-Identifier: GPL-3.0-or-later
//! Simple in-app image viewer for message attachments and photos: the picture
//! scaled to fit, with "Open with…" (default application) and "Save as…".

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use tracing::warn;

use crate::application::TetherApplication;
use crate::i18n::{gettext, gettext_f};
use crate::util;

pub struct ImageViewer;

impl ImageViewer {
    /// Show `path` in a dialog attached to `parent`.
    pub fn show(parent: &impl IsA<gtk::Widget>, path: &str, title: &str) {
        let dialog = adw::Dialog::builder()
            .title(if title.is_empty() {
                util::file_name(path)
            } else {
                title.to_owned()
            })
            .content_width(900)
            .content_height(700)
            .build();
        let header = adw::HeaderBar::new();

        let open = gtk::Button::builder()
            .icon_name("document-open-symbolic")
            .tooltip_text(gettext("Open with the default application"))
            .build();
        let p = path.to_owned();
        open.connect_clicked(move |_| open_with_default_app(&p));
        header.pack_start(&open);

        let save = gtk::Button::builder()
            .icon_name("document-save-symbolic")
            .tooltip_text(gettext("Save a copy…"))
            .build();
        let p = path.to_owned();
        let d = dialog.clone();
        save.connect_clicked(move |_| {
            let p = p.clone();
            let d = d.clone();
            glib::spawn_future_local(async move {
                save_copy(&d, &p).await;
            });
        });
        header.pack_start(&save);

        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .hexpand(true)
            .vexpand(true)
            .build();
        match gdk::Texture::from_filename(path) {
            Ok(t) => picture.set_paintable(Some(&t)),
            Err(e) => {
                warn!(path, "cannot load image: {e}");
                picture.set_paintable(gdk::Paintable::NONE);
            }
        }
        picture.add_css_class("image-viewer");

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&picture));
        view.set_top_bar_style(adw::ToolbarStyle::Raised);
        dialog.set_child(Some(&view));
        dialog.present(Some(parent));
    }
}

/// Launch the default handler for a local file.
pub fn open_with_default_app(path: &str) {
    let file = gio::File::for_path(path);
    let launcher = gtk::FileLauncher::new(Some(&file));
    let window = TetherApplication::default().window();
    glib::spawn_future_local(async move {
        if let Err(e) = launcher.launch_future(window.as_ref()).await {
            warn!("cannot open file: {e}");
            TetherApplication::default().toast(&gettext_f(
                "Could not open the file: {error}",
                &[("error", &e)],
            ));
        }
    });
}

/// Reveal `path` in the file manager.
pub fn open_containing_folder(path: &str) {
    let file = gio::File::for_path(path);
    let launcher = gtk::FileLauncher::new(Some(&file));
    let window = TetherApplication::default().window();
    glib::spawn_future_local(async move {
        if let Err(e) = launcher
            .open_containing_folder_future(window.as_ref())
            .await
        {
            warn!("cannot open folder: {e}");
            TetherApplication::default().toast(&gettext_f(
                "Could not open the folder: {error}",
                &[("error", &e)],
            ));
        }
    });
}

/// "Save as…" for one file: choose a destination, copy.
pub async fn save_copy(parent: &impl IsA<gtk::Widget>, path: &str) {
    let dialog = gtk::FileDialog::builder()
        .title(gettext("Save a copy"))
        .initial_name(util::file_name(path))
        .modal(true)
        .build();
    let root = parent.root().and_downcast::<gtk::Window>();
    match dialog.save_future(root.as_ref()).await {
        Ok(dest) => {
            let src = gio::File::for_path(path);
            match src
                .copy_future(
                    &dest,
                    gio::FileCopyFlags::OVERWRITE,
                    glib::Priority::DEFAULT,
                )
                .0
                .await
            {
                // Translators: {name} is a file name.
                Ok(()) => TetherApplication::default().toast(&gettext_f(
                    "Saved {name}",
                    &[("name", &util::file_name(&dest.uri()))],
                )),
                Err(e) => TetherApplication::default()
                    .toast(&gettext_f("Could not save: {error}", &[("error", &e)])),
            }
        }
        Err(e) => {
            if !e.matches(gtk::DialogError::Dismissed) && !e.matches(gtk::DialogError::Cancelled) {
                warn!("save dialog: {e}");
            }
        }
    }
}
