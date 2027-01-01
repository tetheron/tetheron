// SPDX-License-Identifier: GPL-3.0-or-later
//! Clipboard sync per ADR-0013.
//!
//! * Phone → desktop: on `ClipboardReceived` the text is set on the GDK
//!   clipboard. On X11 that always works. On Wayland a client can only set
//!   the selection while it holds a recent input serial, so when the window
//!   is not focused we additionally post a notification (or an in-app toast
//!   when the window is visible) whose *Copy* action sets the clipboard on
//!   user interaction.
//! * Desktop → phone: the GDK clipboard's `changed` signal is watched; when
//!   the daemon's `ClipboardSync` allows `to_phone`, the text is read and sent
//!   to every connected device with the `clipboard` capability. On Wayland
//!   `changed` only fires while the app is focused (documented limitation).
//! * Loop guard: text we just received from a phone, or just sent, is never
//!   re-sent; content set by this process (`is_local`) is ignored.

use std::cell::RefCell;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use tracing::{debug, info, warn};

use crate::application::TetherApplication;
use crate::i18n::{gettext, gettext_f};
use crate::models::DeviceObject;

/// Longest text we forward automatically (the daemon may cap further).
const MAX_AUTO_CHARS: usize = 64 * 1024;

#[derive(Default)]
pub struct ClipboardSync {
    last_received: RefCell<Option<String>>,
    last_sent: RefCell<Option<String>>,
    debounce: RefCell<Option<glib::SourceId>>,
    handler: RefCell<Option<glib::SignalHandlerId>>,
    /// GDK emits `changed` once when it first learns the clipboard owner; that
    /// initial content predates Tether and must not be pushed to the phone.
    armed: std::cell::Cell<bool>,
}

impl ClipboardSync {
    /// Is the default display a Wayland one?
    pub fn is_wayland() -> bool {
        gdk::Display::default().is_some_and(|d| d.backend().is_wayland())
    }

    /// Tooltip text explaining the platform limitation.
    pub fn send_tooltip() -> String {
        if Self::is_wayland() {
            gettext("Send the desktop clipboard to the phone. On Wayland the clipboard can only be read while Tetheron is focused, so automatic sync works when this window is active; use this button otherwise.")
        } else {
            gettext("Send the desktop clipboard to the phone now (automatic sync is controlled in Preferences)")
        }
    }

    /// Start watching the desktop clipboard.
    pub fn start(&self, app: &TetherApplication) {
        if self.handler.borrow().is_some() {
            return;
        }
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let clipboard = display.clipboard();
        let weak = app.downgrade();
        let id = clipboard.connect_changed(move |cb| {
            let Some(app) = weak.upgrade() else { return };
            let sync = app.clipboard();
            if !sync.armed.replace(true) {
                debug!("clipboard: ignoring the initial owner notification");
                return;
            }
            if cb.is_local() {
                // Content set by this process (e.g. a phone clipboard we applied).
                return;
            }
            sync.schedule_send(&app);
        });
        *self.handler.borrow_mut() = Some(id);
        info!(
            wayland = Self::is_wayland(),
            "clipboard watcher active (desktop → phone when ClipboardSync allows it)"
        );
    }

    /// Debounced automatic send after a `changed` signal.
    fn schedule_send(&self, app: &TetherApplication) {
        if let Some(src) = self.debounce.borrow_mut().take() {
            src.remove();
        }
        let weak = app.downgrade();
        let id = glib::timeout_add_local_once(Duration::from_millis(400), move || {
            let Some(app) = weak.upgrade() else { return };
            app.clipboard().debounce.borrow_mut().take();
            let Some(info) = app.daemon_info() else {
                return;
            };
            if !info.clipboard_sync.allows_to_phone() {
                return;
            }
            let targets: Vec<DeviceObject> = app
                .connected_devices()
                .into_iter()
                .filter(|d| d.has_capability("clipboard"))
                .collect();
            if targets.is_empty() {
                return;
            }
            glib::spawn_future_local(async move {
                let Some(text) = read_clipboard_text().await else {
                    return;
                };
                if text.trim().is_empty() || text.chars().count() > MAX_AUTO_CHARS {
                    return;
                }
                {
                    let sync = app.clipboard();
                    if sync.last_received.borrow().as_deref() == Some(text.as_str())
                        || sync.last_sent.borrow().as_deref() == Some(text.as_str())
                    {
                        debug!("clipboard: skipping text we just exchanged");
                        return;
                    }
                    *sync.last_sent.borrow_mut() = Some(text.clone());
                }
                let backend = app.backend();
                for dev in targets {
                    if let Err(e) = backend.send_clipboard(&dev.id(), &text).await {
                        warn!(device = %dev.name(), "SendClipboard failed: {e}");
                    }
                }
            });
        });
        *self.debounce.borrow_mut() = Some(id);
    }

    /// Explicit "Send clipboard" (button, tray): ignores the sync mode.
    pub fn send_now(&self, app: &TetherApplication, dev: &DeviceObject) {
        let app = app.clone();
        let dev = dev.clone();
        glib::spawn_future_local(async move {
            let Some(text) = read_clipboard_text().await else {
                app.toast(&gettext("The clipboard has no text to send"));
                return;
            };
            if text.trim().is_empty() {
                app.toast(&gettext("The clipboard has no text to send"));
                return;
            }
            *app.clipboard().last_sent.borrow_mut() = Some(text.clone());
            match app.backend().send_clipboard(&dev.id(), &text).await {
                // Translators: {device} is the name of a phone.
                Ok(()) => app.toast(&gettext_f(
                    "Clipboard sent to {device}",
                    &[("device", &dev.name())],
                )),
                Err(e) => app.toast(&gettext_f(
                    "Could not send clipboard: {error}",
                    &[("error", &e)],
                )),
            }
        });
    }

    /// `ClipboardReceived` from a phone.
    pub fn on_received(&self, app: &TetherApplication, dev: &DeviceObject, text: &str) {
        if text.is_empty() {
            return;
        }
        *self.last_received.borrow_mut() = Some(text.to_owned());
        if app
            .daemon_info()
            .is_some_and(|i| !i.clipboard_sync.allows_from_phone())
        {
            debug!("clipboard: from_phone disabled, keeping text for manual copy only");
            return;
        }
        let window_active = app.window().is_some_and(|w| w.is_active());
        let window_visible = app.window().is_some_and(|w| w.is_visible());
        // Always try: on X11 this succeeds unfocused; on Wayland it works when
        // we hold a serial (focused) and is a harmless no-op otherwise.
        let applied = Self::set_text(text);
        let needs_fallback = !applied || (Self::is_wayland() && !window_active);
        let preview = preview(text);
        if !needs_fallback {
            if window_visible {
                // Translators: {device} is the name of a phone, {text} the
                // start of the text that was copied from its clipboard.
                app.toast(&gettext_f(
                    "Copied from {device}: {text}",
                    &[("device", &dev.name()), ("text", &preview)],
                ));
            }
            return;
        }
        if window_visible {
            let toast = adw::Toast::builder()
                // Translators: {device} is the name of a phone, {text} the
                // start of the text in its clipboard.
                .title(gettext_f(
                    "Clipboard from {device}: {text}",
                    &[("device", &dev.name()), ("text", &preview)],
                ))
                .button_label(gettext("Copy"))
                .timeout(8)
                .build();
            let text = text.to_owned();
            let app2 = app.clone();
            toast.connect_button_clicked(move |_| {
                if Self::set_text(&text) {
                    app2.toast(&gettext("Copied to the clipboard"));
                }
            });
            app.add_toast(toast);
        } else {
            // Translators: title of a notification; {device} is the name of a phone.
            let n = gio::Notification::new(&gettext_f(
                "Clipboard from {device}",
                &[("device", &dev.name())],
            ));
            n.set_body(Some(&preview));
            n.set_icon(&gio::ThemedIcon::new("edit-copy-symbolic"));
            n.add_button_with_target_value(
                &gettext("Copy"),
                "app.copy-phone-clipboard",
                Some(&dev.id().to_variant()),
            );
            n.set_default_action_and_target_value(
                "app.select-device",
                Some(&dev.id().to_variant()),
            );
            app.send_notification(Some(&format!("clipboard-{}", dev.id())), &n);
        }
    }

    /// Copy the device's `LastClipboard` to the desktop clipboard (button,
    /// notification action).
    pub fn copy_last(&self, app: &TetherApplication, dev: &DeviceObject) {
        let text = dev.last_clipboard();
        if text.is_empty() {
            app.toast(&gettext("The phone has not shared any clipboard text yet"));
            return;
        }
        *self.last_received.borrow_mut() = Some(text.clone());
        app.withdraw_notification(&format!("clipboard-{}", dev.id()));
        if Self::set_text(&text) {
            app.toast(&gettext("Copied to the clipboard"));
        } else {
            app.toast(&gettext("Could not access the clipboard"));
        }
    }

    /// Set text on the default clipboard. Returns `false` without a display.
    pub fn set_text(text: &str) -> bool {
        match gdk::Display::default() {
            Some(d) => {
                d.clipboard().set_text(text);
                true
            }
            None => false,
        }
    }
}

async fn read_clipboard_text() -> Option<String> {
    let display = gdk::Display::default()?;
    match display.clipboard().read_text_future().await {
        Ok(Some(t)) => Some(t.to_string()),
        Ok(None) => None,
        Err(e) => {
            debug!("clipboard read failed: {e}");
            None
        }
    }
}

/// First line, at most 60 characters.
pub fn preview(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    let mut out: String = line.chars().take(60).collect();
    if line.chars().count() > 60 || text.lines().count() > 1 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::preview;

    #[test]
    fn previews_are_short() {
        assert_eq!(preview("hello"), "hello");
        assert_eq!(preview("a\nb"), "a…");
        let long = "x".repeat(100);
        assert_eq!(preview(&long).chars().count(), 61);
    }
}
