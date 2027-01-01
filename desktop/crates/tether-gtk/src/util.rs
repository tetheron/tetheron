// SPDX-License-Identifier: GPL-3.0-or-later
//! Small formatting helpers shared by widgets, models and the tray.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::backend::{DeviceSnapshot, Message, PairState};
use crate::i18n::{gettext, gettext_f};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// "87 %" or "" when unknown.
pub fn battery_percent(level: i32) -> String {
    if (0..=100).contains(&level) {
        format!("{level}\u{202f}%")
    } else {
        String::new()
    }
}

/// Symbolic battery icon for a level / charging state (Adwaita names).
pub fn battery_icon_name(level: i32, charging: bool) -> &'static str {
    if !(0..=100).contains(&level) {
        return "battery-missing-symbolic";
    }
    match (level, charging) {
        (100, _) => "battery-full-charged-symbolic",
        (l, true) if l >= 90 => "battery-full-charging-symbolic",
        (l, true) if l >= 50 => "battery-good-charging-symbolic",
        (l, true) if l >= 20 => "battery-low-charging-symbolic",
        (l, true) if l >= 5 => "battery-caution-charging-symbolic",
        (_, true) => "battery-empty-charging-symbolic",
        (l, false) if l >= 90 => "battery-full-symbolic",
        (l, false) if l >= 50 => "battery-good-symbolic",
        (l, false) if l >= 20 => "battery-low-symbolic",
        (l, false) if l >= 5 => "battery-caution-symbolic",
        (_, false) => "battery-empty-symbolic",
    }
}

/// Symbolic cellular icon for a 0..=4 level.
pub fn cellular_icon_name(level: u32) -> &'static str {
    match level {
        0 => "network-cellular-signal-none-symbolic",
        1 => "network-cellular-signal-weak-symbolic",
        2 => "network-cellular-signal-ok-symbolic",
        3 => "network-cellular-signal-good-symbolic",
        _ => "network-cellular-signal-excellent-symbolic",
    }
}

/// Symbolic Wi-Fi icon for a 0..=4 level (`-1` = unknown/off).
pub fn wifi_icon_name(level: i32) -> &'static str {
    match level {
        i32::MIN..=-1 => "network-wireless-offline-symbolic",
        0 => "network-wireless-signal-none-symbolic",
        1 => "network-wireless-signal-weak-symbolic",
        2 => "network-wireless-signal-ok-symbolic",
        3 => "network-wireless-signal-good-symbolic",
        _ => "network-wireless-signal-excellent-symbolic",
    }
}

/// Sidebar status line: "Connected · 87 % 🔋" / "Paired, offline" / "Available to pair".
pub fn status_line(d: &DeviceSnapshot) -> String {
    match d.pair_state {
        PairState::RequestedByPeer => return gettext("Wants to pair"),
        PairState::RequestedByUs => return gettext("Pairing…"),
        PairState::Confirming => return gettext("Confirm pairing code"),
        _ => {}
    }
    if d.connected {
        let pct = battery_percent(d.battery_level);
        if pct.is_empty() {
            gettext("Connected")
        } else {
            let battery = if d.battery_charging {
                format!("{pct} \u{26a1}")
            } else {
                format!("{pct} \u{1f50b}")
            };
            // Translators: status of a phone in the sidebar; {battery} is its
            // battery level with a symbol, like "87 % 🔋".
            gettext_f("Connected · {battery}", &[("battery", &battery)])
        }
    } else if d.paired {
        if d.held {
            gettext("Disconnected")
        } else if d.reachable {
            gettext("Paired, reconnecting…")
        } else {
            gettext("Paired, offline")
        }
    } else if d.reachable {
        gettext("Available to pair")
    } else {
        gettext("Seen earlier, offline")
    }
}

/// Human relative time for a Unix-ms timestamp: "now", "5 min", "2 h", "3 d", or a date.
pub fn relative_time(when_ms: u64) -> String {
    if when_ms == 0 {
        return String::new();
    }
    let now = now_ms();
    let delta_s = now.saturating_sub(when_ms) / 1000;
    if when_ms > now + 60_000 {
        return format_clock(when_ms);
    }
    match delta_s {
        // Translators: how long ago something happened: less than a minute.
        0..=59 => gettext("now"),
        // Translators: how long ago something happened, in minutes; keep it short.
        60..=3599 => gettext_f("{n} min", &[("n", &(delta_s / 60))]),
        // Translators: how long ago something happened, in hours; keep it short.
        3600..=86_399 => gettext_f("{n} h", &[("n", &(delta_s / 3600))]),
        // Translators: how long ago something happened, in days; keep it short.
        86_400..=604_799 => gettext_f("{n} d", &[("n", &(delta_s / 86_400))]),
        _ => format_clock(when_ms),
    }
}

fn format_clock(when_ms: u64) -> String {
    gtk::glib::DateTime::from_unix_local((when_ms / 1000) as i64)
        .and_then(|dt| dt.format("%x"))
        .map(|g| g.to_string())
        .unwrap_or_default()
}

/// Thread-list time: "14:32" today, weekday name this week, otherwise a date.
pub fn thread_time(when_ms: u64) -> String {
    if when_ms == 0 {
        return String::new();
    }
    let Ok(dt) = gtk::glib::DateTime::from_unix_local((when_ms / 1000) as i64) else {
        return String::new();
    };
    let Ok(now) = gtk::glib::DateTime::now_local() else {
        return String::new();
    };
    let fmt = if same_day(&dt, &now) {
        "%H:%M".to_owned()
    } else if now.difference(&dt).as_days() < 7 {
        "%a".to_owned()
    } else if dt.year() == now.year() {
        // Translators: date format for a day of this year, like "3 Nov":
        // %-d is the day of the month, %b the short month name. Change only
        // the order and the punctuation.
        gettext("%-d %b")
    } else {
        "%x".to_owned()
    };
    dt.format(&fmt).map(|g| g.to_string()).unwrap_or_default()
}

/// Wall-clock time of a message: "14:32".
pub fn clock_time(when_ms: u64) -> String {
    gtk::glib::DateTime::from_unix_local((when_ms / 1000) as i64)
        .and_then(|dt| dt.format("%H:%M"))
        .map(|g| g.to_string())
        .unwrap_or_default()
}

/// Day separator label: "Today", "Yesterday", "Monday, 3 November" or a full date.
pub fn day_label(when_ms: u64) -> String {
    let Ok(dt) = gtk::glib::DateTime::from_unix_local((when_ms / 1000) as i64) else {
        return String::new();
    };
    let Ok(now) = gtk::glib::DateTime::now_local() else {
        return String::new();
    };
    if same_day(&dt, &now) {
        return gettext("Today");
    }
    if let Ok(yesterday) = now.add_days(-1) {
        if same_day(&dt, &yesterday) {
            return gettext("Yesterday");
        }
    }
    let fmt = if dt.year() == now.year() {
        // Translators: date format for a day of this year, like "Monday,
        // 3 November": %A is the weekday, %-d the day of the month, %B the
        // month name. Change only the order and the punctuation.
        gettext("%A, %-d %B")
    } else {
        // Translators: date format with the year, like "Monday, 3 November
        // 2025": %A is the weekday, %-d the day of the month, %B the month
        // name, %Y the year. Change only the order and the punctuation.
        gettext("%A, %-d %B %Y")
    };
    dt.format(&fmt).map(|g| g.to_string()).unwrap_or_default()
}

fn same_day(a: &gtk::glib::DateTime, b: &gtk::glib::DateTime) -> bool {
    a.year() == b.year() && a.day_of_year() == b.day_of_year()
}

/// "Samsung SM-S921B · Android 15" from the device-info properties.
pub fn device_subtitle(d: &DeviceSnapshot) -> String {
    let mut parts: Vec<String> = Vec::new();
    let hw = [d.manufacturer.as_str(), d.model.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    if !hw.is_empty() {
        parts.push(hw);
    }
    if !d.os_version.is_empty() {
        parts.push(d.os_version.clone());
    }
    if parts.is_empty() {
        match d.kind {
            crate::backend::DeviceKind::Phone => gettext("Phone"),
            crate::backend::DeviceKind::Tablet => gettext("Tablet"),
            // Translators: a kind of device: a desktop computer.
            crate::backend::DeviceKind::Desktop => gettext("Desktop"),
            crate::backend::DeviceKind::Unknown => gettext("Device"),
        }
    } else {
        parts.join(" · ")
    }
}

/// Shorten a 64-hex id for display: "5b7ad2d1…b0c915".
pub fn short_id(id: &str) -> String {
    if id.len() > 16 {
        format!("{}…{}", &id[..8], &id[id.len() - 6..])
    } else {
        id.to_owned()
    }
}

/// "1.2 MB", "340 kB", "12 B".
pub fn format_size(bytes: u64) -> String {
    const UNITS: usize = 5;
    if bytes < 1000 {
        // Translators: a file size in bytes.
        return gettext_f("{size} B", &[("size", &bytes)]);
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS - 1 {
        value /= 1000.0;
        unit += 1;
    }
    let size = if value >= 100.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    };
    let size: &[(&str, &dyn std::fmt::Display)] = &[("size", &size)];
    match unit {
        // Translators: a file size in kilobytes (1000 bytes).
        1 => gettext_f("{size} kB", size),
        // Translators: a file size in megabytes.
        2 => gettext_f("{size} MB", size),
        // Translators: a file size in gigabytes.
        3 => gettext_f("{size} GB", size),
        // Translators: a file size in terabytes.
        _ => gettext_f("{size} TB", size),
    }
}

/// "3:07" or "1:02:45".
pub fn format_duration(ms: u64) -> String {
    let total = ms / 1000;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Digits for phone matching. Digits in an email address are part of the address.
pub fn phone_digits(address: &str) -> String {
    if address.contains('@') {
        return String::new();
    }
    address.chars().filter(|c| c.is_ascii_digit()).collect()
}

/// Compare phone numbers by digits and other addresses by their full, lower-case text.
pub fn normalize_address(a: &str) -> String {
    let digits = phone_digits(a);
    if digits.is_empty() {
        a.trim().to_lowercase()
    } else {
        digits
    }
}

/// Up to two initials for an avatar: "Ada Lovelace" → "AL", "+45 …" → "#".
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let mut out: String = words
        .iter()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .collect::<String>()
        .to_uppercase();
    if out.chars().all(|c| c.is_ascii_digit()) || out.is_empty() {
        out = "#".to_owned();
    }
    out
}

/// Thread snippet for a message: "You: …", "📷 Photo", "📎 name".
pub fn snippet_for(m: &Message) -> String {
    let from = |text: String| {
        if m.kind.is_outgoing() {
            // Translators: in the list of conversations, before the last
            // message when the user sent it; {message} is its text.
            gettext_f("You: {message}", &[("message", &text)])
        } else {
            text
        }
    };
    if m.body.trim().is_empty() {
        if let Some(a) = m.attachments.first() {
            if a.is_image() {
                // Translators: a message that is a photo, in the list of conversations.
                return from(gettext("📷 Photo"));
            }
            if a.is_video() {
                // Translators: a message that is a video, in the list of conversations.
                return from(gettext("🎬 Video"));
            }
            return from(format!("📎 {}", a.name));
        }
        if !m.subject.is_empty() {
            return from(m.subject.clone());
        }
        return String::new();
    }
    let one_line: String = m.body.split_whitespace().collect::<Vec<_>>().join(" ");
    from(one_line)
}

/// File name component of a path for display.
pub fn file_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned())
}

/// Symbolic icon for a MIME type.
pub fn mime_icon_name(mime: &str) -> &'static str {
    if mime.starts_with("image/") {
        "image-x-generic-symbolic"
    } else if mime.starts_with("video/") {
        "video-x-generic-symbolic"
    } else if mime.starts_with("audio/") {
        "audio-x-generic-symbolic"
    } else if mime == "application/pdf" || mime.starts_with("text/") {
        "x-office-document-symbolic"
    } else if mime.contains("zip") || mime.contains("compressed") || mime.contains("tar") {
        "package-x-generic-symbolic"
    } else {
        "text-x-generic-symbolic"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Attachment, MessageType};

    #[test]
    fn status_lines() {
        let mut d = DeviceSnapshot {
            connected: true,
            paired: true,
            battery_level: 87,
            ..Default::default()
        };
        assert_eq!(status_line(&d), "Connected · 87\u{202f}% \u{1f50b}");
        d.connected = false;
        d.reachable = false;
        assert_eq!(status_line(&d), "Paired, offline");
        d.held = true;
        assert_eq!(status_line(&d), "Disconnected");
        d.held = false;
        d.reachable = true;
        assert_eq!(status_line(&d), "Paired, reconnecting…");
        d.paired = false;
        assert_eq!(status_line(&d), "Available to pair");
    }

    #[test]
    fn battery_icons() {
        assert_eq!(battery_icon_name(-1, false), "battery-missing-symbolic");
        assert_eq!(
            battery_icon_name(100, true),
            "battery-full-charged-symbolic"
        );
        assert_eq!(
            battery_icon_name(55, true),
            "battery-good-charging-symbolic"
        );
        assert_eq!(battery_icon_name(3, false), "battery-empty-symbolic");
        assert_eq!(
            cellular_icon_name(4),
            "network-cellular-signal-excellent-symbolic"
        );
        assert_eq!(wifi_icon_name(-1), "network-wireless-offline-symbolic");
    }

    #[test]
    fn short_ids() {
        assert_eq!(short_id("abc"), "abc");
        assert_eq!(
            short_id("5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915"),
            "5b7ad2d1…b0c915"
        );
    }

    #[test]
    fn sizes_and_durations() {
        assert_eq!(format_size(12), "12 B");
        assert_eq!(format_size(340_000), "340 kB");
        assert_eq!(format_size(1_234_567), "1.2 MB");
        assert_eq!(format_duration(187_000), "3:07");
        assert_eq!(format_duration(3_765_000), "1:02:45");
    }

    #[test]
    fn addresses_and_initials() {
        assert_eq!(normalize_address("+45 12 34 56 78"), "4512345678");
        assert_eq!(normalize_address("Ada@Example.org "), "ada@example.org");
        assert_eq!(initials("Ada Lovelace"), "AL");
        assert_eq!(initials("grace"), "G");
        assert_eq!(initials("+45 12 34"), "#");
    }

    #[test]
    fn email_recipients_with_digits_stay_distinct() {
        let email = normalize_address(" Ada2026@Example.org ");
        assert_eq!(email, "ada2026@example.org");
        assert_ne!(email, normalize_address("bob2026@example.net"));
        assert_ne!(email, normalize_address("2026"));
    }

    #[test]
    fn phone_suggestions_ignore_digits_in_email_addresses() {
        assert!(phone_digits("ada2026@example.org").is_empty());
        assert!(phone_digits("ada@example2.org").is_empty());
        assert_eq!(phone_digits("+1 (202) 555-0100"), "12025550100");
    }

    #[test]
    fn snippets() {
        let mut m = Message {
            body: "hello\nworld".into(),
            kind: MessageType::Sent,
            ..Default::default()
        };
        assert_eq!(snippet_for(&m), "You: hello world");
        m.body.clear();
        m.kind = MessageType::Inbox;
        m.attachments.push(Attachment {
            mime: "image/jpeg".into(),
            ..Default::default()
        });
        assert_eq!(snippet_for(&m), "📷 Photo");
        assert_eq!(
            mime_icon_name("application/pdf"),
            "x-office-document-symbolic"
        );
    }
}
