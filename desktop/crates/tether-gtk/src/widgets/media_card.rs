// SPDX-License-Identifier: GPL-3.0-or-later
//! "Now playing" card: album art, title/artist/album, previous / play-pause /
//! next, a seek bar that advances locally between phone updates, a session
//! picker when several apps play, and the music volume slider.

use std::cell::{Cell, OnceCell, RefCell};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};
use tracing::debug;

use crate::application::TetherApplication;
use crate::backend::{MediaAction, MediaSession};
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;
use crate::util;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MediaCard {
        pub device: OnceCell<DeviceObject>,
        pub handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub art: gtk::Picture,
        pub art_fallback: gtk::Image,
        pub title: gtk::Label,
        pub artist: gtk::Label,
        pub app_label: gtk::Label,
        pub session_picker: gtk::DropDown,
        pub prev: gtk::Button,
        pub play: gtk::Button,
        pub next: gtk::Button,
        pub seek: gtk::Scale,
        pub elapsed: gtk::Label,
        pub remaining: gtk::Label,
        pub volume_box: gtk::Box,
        pub volume: gtk::Scale,
        pub volume_icon: gtk::Image,
        /// Index of the shown session in the device's list.
        pub current: Cell<usize>,
        /// Guard against our own programmatic updates.
        pub updating: Cell<bool>,
        pub seeking: Cell<bool>,
        pub volume_timer: RefCell<Option<glib::SourceId>>,
        pub last_art_path: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaCard {
        const NAME: &'static str = "TetherMediaCard";
        type Type = super::MediaCard;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for MediaCard {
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
            if let Some(src) = self.volume_timer.borrow_mut().take() {
                src.remove();
            }
        }
    }
    impl WidgetImpl for MediaCard {}
    impl BinImpl for MediaCard {}
}

glib::wrapper! {
    pub struct MediaCard(ObjectSubclass<imp::MediaCard>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for MediaCard {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaCard {
    /// An unbound card; call [`MediaCard::bind`] once the device is known.
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn device(&self) -> Option<DeviceObject> {
        self.imp().device.get().cloned()
    }

    /// Bind (once) to a device.
    pub fn bind(&self, device: &DeviceObject) {
        let imp = self.imp();
        if imp.device.get().is_some() {
            return;
        }
        imp.device.set(device.clone()).expect("checked above");
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_media_sessions_changed(move |_| {
                if let Some(c) = weak.upgrade() {
                    c.refresh();
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_volumes_changed(move |_| {
                if let Some(c) = weak.upgrade() {
                    c.refresh_volume();
                }
            }));
        let weak = self.downgrade();
        imp.handlers
            .borrow_mut()
            .push(device.connect_connected_notify(move |_| {
                if let Some(c) = weak.upgrade() {
                    c.refresh();
                }
            }));
        self.refresh();
        self.refresh_volume();

        // Advance the seek bar once a second while something plays.
        let weak = self.downgrade();
        glib::timeout_add_local(Duration::from_secs(1), move || {
            let Some(card) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if card.is_mapped() {
                card.tick();
            }
            glib::ControlFlow::Continue
        });
    }

    fn build_ui(&self) {
        let imp = self.imp();
        self.set_visible(false);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
        card.add_css_class("card");
        card.add_css_class("media-card");

        let top = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let art_frame = gtk::Overlay::new();
        imp.art.set_size_request(96, 96);
        imp.art.set_content_fit(gtk::ContentFit::Cover);
        imp.art.set_can_shrink(true);
        imp.art.add_css_class("media-art");
        art_frame.set_child(Some(&imp.art));
        imp.art_fallback
            .set_icon_name(Some("audio-x-generic-symbolic"));
        imp.art_fallback.set_pixel_size(40);
        imp.art_fallback.add_css_class("dim-label");
        imp.art_fallback.set_halign(gtk::Align::Center);
        imp.art_fallback.set_valign(gtk::Align::Center);
        imp.art_fallback.set_can_target(false);
        art_frame.add_overlay(&imp.art_fallback);
        top.append(&art_frame);

        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.set_hexpand(true);
        texts.set_valign(gtk::Align::Center);
        imp.app_label.add_css_class("caption");
        imp.app_label.add_css_class("dim-label");
        imp.app_label.set_xalign(0.0);
        imp.app_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        texts.append(&imp.app_label);
        imp.title.add_css_class("title-3");
        imp.title.set_xalign(0.0);
        imp.title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.title.set_lines(2);
        imp.title.set_wrap(true);
        texts.append(&imp.title);
        imp.artist.set_xalign(0.0);
        imp.artist.add_css_class("dim-label");
        imp.artist.set_ellipsize(gtk::pango::EllipsizeMode::End);
        texts.append(&imp.artist);
        top.append(&texts);

        imp.session_picker.set_valign(gtk::Align::Start);
        imp.session_picker.set_visible(false);
        imp.session_picker.add_css_class("flat");
        let card_ref = self.clone();
        imp.session_picker.connect_selected_notify(move |dd| {
            if card_ref.imp().updating.get() {
                return;
            }
            card_ref.imp().current.set(dd.selected() as usize);
            card_ref.refresh();
        });
        top.append(&imp.session_picker);
        card.append(&top);

        // Seek row.
        let seek_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        imp.elapsed.add_css_class("caption");
        imp.elapsed.add_css_class("numeric");
        imp.elapsed.add_css_class("dim-label");
        imp.elapsed.set_width_chars(5);
        seek_row.append(&imp.elapsed);
        imp.seek.set_orientation(gtk::Orientation::Horizontal);
        imp.seek.set_hexpand(true);
        imp.seek.set_draw_value(false);
        imp.seek.set_range(0.0, 1.0);
        imp.seek.add_css_class("media-seek");
        let card_ref = self.clone();
        imp.seek.connect_change_value(move |_, _, value| {
            card_ref.seek_to(value);
            glib::Propagation::Proceed
        });
        seek_row.append(&imp.seek);
        imp.remaining.add_css_class("caption");
        imp.remaining.add_css_class("numeric");
        imp.remaining.add_css_class("dim-label");
        imp.remaining.set_width_chars(6);
        seek_row.append(&imp.remaining);
        card.append(&seek_row);

        // Controls + volume.
        let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        imp.prev.set_icon_name("media-skip-backward-symbolic");
        imp.prev.add_css_class("circular");
        imp.prev.add_css_class("flat");
        // Translators: tooltip of the button that goes to the previous track.
        imp.prev.set_tooltip_text(Some(&gettext("Previous")));
        imp.play.set_icon_name("media-playback-start-symbolic");
        imp.play.add_css_class("circular");
        imp.play.add_css_class("suggested-action");
        imp.play.add_css_class("media-play");
        imp.play.set_tooltip_text(Some(&gettext("Play / pause")));
        imp.next.set_icon_name("media-skip-forward-symbolic");
        imp.next.add_css_class("circular");
        imp.next.add_css_class("flat");
        // Translators: tooltip of the button that goes to the next track.
        imp.next.set_tooltip_text(Some(&gettext("Next")));
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        controls.append(&imp.prev);
        controls.append(&imp.play);
        controls.append(&imp.next);
        bottom.append(&controls);
        for (btn, action) in [
            (&imp.prev, MediaAction::Prev),
            (&imp.play, MediaAction::Toggle),
            (&imp.next, MediaAction::Next),
        ] {
            let card_ref = self.clone();
            btn.connect_clicked(move |_| card_ref.command(action, 0));
        }

        imp.volume_box.set_orientation(gtk::Orientation::Horizontal);
        imp.volume_box.set_spacing(6);
        imp.volume_box.set_hexpand(true);
        imp.volume_box.set_halign(gtk::Align::End);
        imp.volume_icon
            .set_icon_name(Some("audio-volume-high-symbolic"));
        imp.volume_icon.add_css_class("dim-label");
        imp.volume_box.append(&imp.volume_icon);
        imp.volume.set_orientation(gtk::Orientation::Horizontal);
        imp.volume.set_draw_value(false);
        imp.volume.set_size_request(100, -1);
        imp.volume
            .set_tooltip_text(Some(&gettext("Phone media volume")));
        let card_ref = self.clone();
        imp.volume.connect_value_changed(move |s| {
            if card_ref.imp().updating.get() {
                return;
            }
            card_ref.schedule_volume(s.value().round() as u32);
        });
        imp.volume_box.append(&imp.volume);
        bottom.append(&imp.volume_box);
        card.append(&bottom);

        self.set_child(Some(&card));
    }

    fn sessions(&self) -> Vec<MediaSession> {
        self.device()
            .map(|d| d.media_sessions())
            .unwrap_or_default()
    }

    fn current_session(&self) -> Option<MediaSession> {
        let sessions = self.sessions();
        let idx = self
            .imp()
            .current
            .get()
            .min(sessions.len().saturating_sub(1));
        sessions.get(idx).cloned()
    }

    fn refresh(&self) {
        let imp = self.imp();
        let Some(dev) = self.device() else {
            self.set_visible(false);
            return;
        };
        let sessions = dev.media_sessions();
        let show = dev.connected() && dev.has_capability("media") && !sessions.is_empty();
        self.set_visible(show);
        if !show {
            return;
        }
        imp.updating.set(true);
        if imp.current.get() >= sessions.len() {
            imp.current.set(0);
        }
        // Session picker.
        imp.session_picker.set_visible(sessions.len() > 1);
        if sessions.len() > 1 {
            let names: Vec<String> = sessions
                .iter()
                .map(|s| {
                    if s.app_name.is_empty() {
                        s.package.clone()
                    } else {
                        s.app_name.clone()
                    }
                })
                .collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            imp.session_picker
                .set_model(Some(&gtk::StringList::new(&refs)));
            imp.session_picker.set_selected(imp.current.get() as u32);
        }
        let s = &sessions[imp.current.get()];
        imp.app_label.set_text(&if s.app_name.is_empty() {
            s.package.clone()
        } else {
            s.app_name.clone()
        });
        imp.title.set_text(&if s.title.is_empty() {
            // Translators: shown in place of the title of a track that has none.
            gettext("Unknown title")
        } else {
            s.title.clone()
        });
        let artist = [s.artist.as_str(), s.album.as_str()]
            .iter()
            .filter(|x| !x.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" · ");
        imp.artist.set_text(&artist);
        imp.artist.set_visible(!artist.is_empty());
        if *imp.last_art_path.borrow() != s.art_path {
            *imp.last_art_path.borrow_mut() = s.art_path.clone();
            let tex = if s.art_path.is_empty() {
                None
            } else {
                gdk::Texture::from_filename(&s.art_path)
                    .map_err(|e| debug!(path = %s.art_path, "cannot load album art: {e}"))
                    .ok()
            };
            imp.art_fallback.set_visible(tex.is_none());
            match tex {
                Some(t) => imp.art.set_paintable(Some(&t)),
                None => imp.art.set_paintable(gdk::Paintable::NONE),
            }
        }
        imp.play.set_icon_name(if s.playing {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        });
        // Toggle is accepted by every Android session even when the flags
        // are conservative, so the button stays usable.
        imp.play.set_sensitive(true);
        imp.prev.set_sensitive(s.can_prev);
        imp.next.set_sensitive(s.can_next);
        imp.seek.set_sensitive(s.can_seek && s.duration_ms > 0);
        imp.seek.set_range(0.0, s.duration_ms.max(1) as f64);
        imp.updating.set(false);
        self.tick();
    }

    /// Update the seek bar from the extrapolated position.
    fn tick(&self) {
        let imp = self.imp();
        if imp.seeking.get() {
            return;
        }
        let Some(s) = self.current_session() else {
            return;
        };
        let pos = s.position_at(util::now_ms());
        imp.updating.set(true);
        imp.seek.set_value(pos as f64);
        imp.updating.set(false);
        imp.elapsed.set_text(&util::format_duration(pos));
        imp.remaining.set_text(&if s.duration_ms > 0 {
            format!(
                "-{}",
                util::format_duration(s.duration_ms.saturating_sub(pos))
            )
        } else {
            String::new()
        });
    }

    fn refresh_volume(&self) {
        let imp = self.imp();
        let Some(dev) = self.device() else { return };
        let music = dev.volumes().into_iter().find(|v| v.stream == "music");
        let show = dev.has_capability("volume") && music.is_some();
        imp.volume_box.set_visible(show);
        let Some(v) = music else { return };
        imp.updating.set(true);
        imp.volume.set_range(0.0, v.max.max(1) as f64);
        imp.volume.set_value(v.level as f64);
        imp.updating.set(false);
        imp.volume_icon
            .set_icon_name(Some(if v.muted || v.level == 0 {
                "audio-volume-muted-symbolic"
            } else if v.level * 3 <= v.max {
                "audio-volume-low-symbolic"
            } else if v.level * 3 <= v.max * 2 {
                "audio-volume-medium-symbolic"
            } else {
                "audio-volume-high-symbolic"
            }));
    }

    fn command(&self, action: MediaAction, position_ms: u64) {
        let Some(dev) = self.device() else { return };
        let Some(s) = self.current_session() else {
            return;
        };
        let backend = TetherApplication::default().backend();
        let id = dev.id();
        glib::spawn_future_local(async move {
            if let Err(e) = backend.media_command(&id, &s.id, action, position_ms).await {
                // Translators: play, pause, next, previous or seek did not
                // reach the phone; {error} says why.
                TetherApplication::default().toast(&gettext_f(
                    "Media command failed: {error}",
                    &[("error", &e)],
                ));
            }
        });
    }

    fn seek_to(&self, value: f64) {
        let imp = self.imp();
        if imp.updating.get() {
            return;
        }
        let Some(s) = self.current_session() else {
            return;
        };
        let pos = (value.max(0.0) as u64).min(s.duration_ms);
        // Ignore no-op emissions (e.g. a scroll event that lands on the current value).
        if pos.abs_diff(s.position_at(util::now_ms())) < 1000 {
            return;
        }
        imp.elapsed.set_text(&util::format_duration(pos));
        // Debounce drags: only the last position within 250 ms is sent.
        imp.seeking.set(true);
        let weak = self.downgrade();
        glib::timeout_add_local_once(Duration::from_millis(250), move || {
            if let Some(card) = weak.upgrade() {
                card.imp().seeking.set(false);
                card.command(MediaAction::Seek, pos);
            }
        });
    }

    fn schedule_volume(&self, level: u32) {
        let imp = self.imp();
        if let Some(src) = imp.volume_timer.borrow_mut().take() {
            src.remove();
        }
        let weak = self.downgrade();
        let id = glib::timeout_add_local_once(Duration::from_millis(150), move || {
            let Some(card) = weak.upgrade() else { return };
            card.imp().volume_timer.borrow_mut().take();
            let Some(dev) = card.device() else { return };
            let backend = TetherApplication::default().backend();
            let id = dev.id();
            glib::spawn_future_local(async move {
                if let Err(e) = backend.set_volume(&id, "music", level).await {
                    TetherApplication::default().toast(&gettext_f(
                        "Volume change failed: {error}",
                        &[("error", &e)],
                    ));
                }
            });
        });
        *imp.volume_timer.borrow_mut() = Some(id);
    }
}
