// SPDX-License-Identifier: GPL-3.0-or-later
//! `AdwAvatar` helpers: contact photo from a cached path, initials otherwise.

use std::cell::RefCell;
use std::collections::HashMap;

use gtk::gdk;
use tracing::debug;

use crate::util;

thread_local! {
    /// Decoded contact photos by path (small, shared across rows).
    static CACHE: RefCell<HashMap<String, gdk::Texture>> = RefCell::new(HashMap::new());
}

/// Texture for a contact photo path, cached for the process lifetime.
pub fn photo_texture(path: &str) -> Option<gdk::Texture> {
    if path.is_empty() {
        return None;
    }
    if let Some(t) = CACHE.with(|c| c.borrow().get(path).cloned()) {
        return Some(t);
    }
    match gdk::Texture::from_filename(path) {
        Ok(t) => {
            CACHE.with(|c| c.borrow_mut().insert(path.to_owned(), t.clone()));
            Some(t)
        }
        Err(e) => {
            debug!(path, "cannot load contact photo: {e}");
            None
        }
    }
}

/// Build an avatar for `name` with an optional photo.
pub fn make(size: i32, name: &str, photo_path: &str, group: bool) -> adw::Avatar {
    let avatar = adw::Avatar::new(size, None, true);
    update(&avatar, name, photo_path, group);
    avatar
}

/// Re-bind an avatar to a (possibly changed) name/photo.
pub fn update(avatar: &adw::Avatar, name: &str, photo_path: &str, group: bool) {
    let initials = util::initials(name);
    // AdwAvatar derives initials from `text`; "#" for numbers-only names.
    avatar.set_text(Some(if initials == "#" { "#" } else { name }));
    avatar.set_show_initials(initials != "#");
    if group {
        avatar.set_icon_name(Some("system-users-symbolic"));
        avatar.set_show_initials(false);
    } else if initials == "#" {
        avatar.set_icon_name(Some("avatar-default-symbolic"));
    } else {
        avatar.set_icon_name(None);
    }
    match photo_texture(photo_path) {
        Some(t) => avatar.set_custom_image(Some(&t)),
        None => avatar.set_custom_image(gdk::Paintable::NONE),
    }
}
