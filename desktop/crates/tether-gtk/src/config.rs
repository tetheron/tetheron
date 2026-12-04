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
        return Err(std::io::Error::other("no config directory"));
    };
    if enabled {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let exec = std::env::current_exe()
            .ok()
            .and_then(|p| {
                // Prefer a bare `tether` when it is installed on PATH-like locations;
                // otherwise pin the absolute path so dev builds work too.
                let s = p.to_string_lossy().to_string();
                if s.starts_with("/usr/") || s.starts_with("/app/") {
                    None
                } else {
                    Some(s)
                }
            })
            .unwrap_or_else(|| "tether".to_owned());
        let contents = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Tetheron\n\
             Comment=Keep your phone connected in the background\n\
             Exec={exec} --background\n\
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
