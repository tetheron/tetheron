// SPDX-License-Identifier: GPL-3.0-or-later
//! Small formatting helpers shared by widgets, models and the tray.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::backend::{DeviceSnapshot, Message, PairState};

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
        PairState::RequestedByPeer => return "Wants to pair".to_owned(),
        PairState::RequestedByUs => return "Pairing…".to_owned(),
        PairState::Confirming => return "Confirm pairing code".to_owned(),
        _ => {}
    }
    if d.connected {
        let pct = battery_percent(d.battery_level);
        if pct.is_empty() {
            "Connected".to_owned()
        } else if d.battery_charging {
            format!("Connected · {pct} \u{26a1}")
        } else {
            format!("Connected · {pct} \u{1f50b}")
        }
    } else if d.paired {
        if d.held {
            "Disconnected".to_owned()
        } else if d.reachable {
            "Paired, reconnecting…".to_owned()
        } else {
            "Paired, offline".to_owned()
        }
    } else if d.reachable {
        "Available to pair".to_owned()
    } else {
        "Seen earlier, offline".to_owned()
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
        0..=59 => "now".to_owned(),
        60..=3599 => format!("{} min", delta_s / 60),
        3600..=86_399 => format!("{} h", delta_s / 3600),
        86_400..=604_799 => format!("{} d", delta_s / 86_400),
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
        "%H:%M"
    } else if now.difference(&dt).as_days() < 7 {
        "%a"
    } else if dt.year() == now.year() {
        "%-d %b"
    } else {
        "%x"
    };
    dt.format(fmt).map(|g| g.to_string()).unwrap_or_default()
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
        return "Today".to_owned();
    }
    if let Ok(yesterday) = now.add_days(-1) {
        if same_day(&dt, &yesterday) {
            return "Yesterday".to_owned();
        }
    }
    let fmt = if dt.year() == now.year() {
        "%A, %-d %B"
    } else {
        "%A, %-d %B %Y"
    };
    dt.format(fmt).map(|g| g.to_string()).unwrap_or_default()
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
            crate::backend::DeviceKind::Phone => "Phone".to_owned(),
            crate::backend::DeviceKind::Tablet => "Tablet".to_owned(),
            crate::backend::DeviceKind::Desktop => "Desktop".to_owned(),
            crate::backend::DeviceKind::Unknown => "Device".to_owned(),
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
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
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

/// Digits only, for comparing phone numbers.
pub fn normalize_address(a: &str) -> String {
    let digits: String = a.chars().filter(|c| c.is_ascii_digit()).collect();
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
    let prefix = if m.kind.is_outgoing() { "You: " } else { "" };
    if m.body.trim().is_empty() {
        if let Some(a) = m.attachments.first() {
            if a.is_image() {
                return format!("{prefix}📷 Photo");
            }
            if a.is_video() {
                return format!("{prefix}🎬 Video");
            }
            return format!("{prefix}📎 {}", a.name);
        }
        if !m.subject.is_empty() {
            return format!("{prefix}{}", m.subject);
        }
        return String::new();
    }
    let one_line: String = m.body.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{prefix}{one_line}")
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
