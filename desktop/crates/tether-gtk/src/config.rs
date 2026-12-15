// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-user UI settings in `$XDG_CONFIG_HOME/tether/gtk.toml` and the
//! autostart entry in `$XDG_CONFIG_HOME/autostart/`.
//!
//! Daemon-side settings (name, discoverable, desktop notifications) live in
//! the daemon and are reached over D-Bus; only presentation choices are here.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::i18n::gettext;

pub const APP_ID: &str = "org.tether.Tether";
/// Application id used by `tether --mock` so a mock instance can run next to the real app.
pub const APP_ID_MOCK: &str = "org.tether.Tether.Mock";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GtkConfig {
    /// Show a StatusNotifierItem tray icon and keep running when the window is closed.
    pub show_tray: bool,
    pub window_width: i32,
    pub window_height: i32,
    pub window_maximized: bool,
    /// Turn the phone's own screen off when a mirror window opens.
    pub mirror_screen_off: bool,
    /// Skip hardware video decoders in the mirror window.
    pub mirror_software_decoding: bool,
    /// Longest side of the mirrored video in pixels, 0 = the phone's own size.
    pub mirror_max_size: u32,
    /// Video bitrate in bit/s, 0 = the phone's default (8 Mbit/s).
    pub mirror_bitrate: u32,
    /// Last content size (logical pixels) of each app's window, by package.
    pub app_sizes: BTreeMap<String, (i32, i32)>,
    /// Recently opened apps per device id, most recent first.
    pub app_recents: BTreeMap<String, Vec<String>>,
    /// Show preinstalled apps in the launcher.
    pub apps_show_system: bool,
    /// The SIM (`sub_id`) last chosen in the dialer, per device id.
    pub call_sim: BTreeMap<String, i32>,
    /// The SIM (`sub_id`) last chosen for a text message, per device id.
    pub message_sim: BTreeMap<String, i32>,
}

impl Default for GtkConfig {
    fn default() -> Self {
        Self {
            show_tray: true,
            window_width: 900,
            window_height: 640,
            window_maximized: false,
            mirror_screen_off: false,
            mirror_software_decoding: false,
            mirror_max_size: 0,
            mirror_bitrate: 0,
            app_sizes: BTreeMap::new(),
            app_recents: BTreeMap::new(),
            apps_show_system: false,
            call_sim: BTreeMap::new(),
            message_sim: BTreeMap::new(),
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.config_dir().to_path_buf())
}

pub fn config_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("tether").join("gtk.toml"))
}

pub fn autostart_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("autostart").join(format!("{APP_ID}.desktop")))
}

impl GtkConfig {
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        match fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).unwrap_or_else(|e| {
                warn!(path = %path.display(), "invalid gtk.toml, using defaults: {e}");
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        let Some(path) = config_path() else { return };
        if let Some(parent) = path.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                warn!("cannot create {}: {e}", parent.display());
                return;
            }
        }
        match toml::to_string_pretty(self) {
            Ok(s) => {
                if let Err(e) = fs::write(&path, s) {
                    warn!("cannot write {}: {e}", path.display());
                }
            }
            Err(e) => warn!("cannot serialise config: {e}"),
        }
    }
}

/// Is the autostart entry present (and not disabled)?
pub fn autostart_enabled() -> bool {
    let Some(path) = autostart_path() else {
        return false;
    };
    match fs::read_to_string(path) {
        Ok(s) => !s
            .lines()
            .any(|l| l.trim().eq_ignore_ascii_case("Hidden=true")),
        Err(_) => false,
    }
}

/// Create or remove `~/.config/autostart/org.tether.Tether.desktop`.
pub fn set_autostart(enabled: bool) -> std::io::Result<()> {
    let Some(path) = autostart_path() else {
        // Translators: an error, shown after "Could not …: ".
        return Err(std::io::Error::other(gettext("no config directory")));
    };
    if enabled {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        // The AppImage's launcher, a bare `tether` for an installed build,
        // or the absolute path so that development builds work too.
        let exec = crate::apps::pin::exec_value(
            &crate::apps::pin::this_launcher_program(),
            &["--background"],
        );
        // Translators: description of the entry that starts the app when
        // the user logs in; shown in the desktop's list of startup programs.
        let comment =
            crate::apps::pin::escape_value(&gettext("Keep your phone connected in the background"));
        let contents = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Tetheron\n\
             Comment={comment}\n\
             Exec={exec}\n\
             Icon={APP_ID}\n\
             Terminal=false\n\
             NoDisplay=true\n\
             X-GNOME-Autostart-enabled=true\n\
             X-GNOME-Autostart-Delay=5\n\
             StartupNotify=false\n"
        );
        fs::write(path, contents)
    } else {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembered_sims_round_trip_and_default_to_none() {
        // A file written before the SIM maps existed still loads.
        let old: GtkConfig = toml::from_str("show_tray = false\n").unwrap();
        assert!(old.call_sim.is_empty() && old.message_sim.is_empty());

        let mut cfg = GtkConfig::default();
        cfg.call_sim.insert("abc".into(), 2);
        cfg.message_sim.insert("abc".into(), 1);
        let back: GtkConfig = toml::from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!(back.call_sim.get("abc"), Some(&2));
        assert_eq!(back.message_sim.get("abc"), Some(&1));
        assert_eq!(back, cfg);
    }
}
