// SPDX-License-Identifier: GPL-3.0-or-later
//! Small formatting helpers shared by widgets and the tray.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::backend::{DeviceSnapshot, PairState};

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
        if d.reachable {
            "Paired, not connected".to_owned()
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

#[cfg(test)]
mod tests {
    use super::*;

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
        d.paired = false;
        d.reachable = true;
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
    }

    #[test]
    fn short_ids() {
        assert_eq!(short_id("abc"), "abc");
        assert_eq!(
            short_id("5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915"),
            "5b7ad2d1…b0c915"
        );
    }
}
