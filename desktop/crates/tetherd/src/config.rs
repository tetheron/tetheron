// SPDX-License-Identifier: GPL-3.0-or-later
//! `$XDG_CONFIG_HOME/tether/config.toml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

fn yes() -> bool {
    true
}

/// Per-device settings.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DeviceConfig {
    /// Android package names whose notifications are not mirrored.
    pub blocked_packages: Vec<String>,
    /// Sync SMS/MMS threads (default true).
    #[serde(default = "yes")]
    pub sync_messages: bool,
    /// Sync contacts (default true).
    #[serde(default = "yes")]
    pub sync_contacts: bool,
    /// Index the photo gallery on demand (default true).
    #[serde(default = "yes")]
    pub sync_photos: bool,
    /// The phone's Bluetooth address once it was matched/paired through
    /// BlueZ (the phone cannot report it itself).
    pub bt_address: String,
    /// Hardware serial (`ro.serialno`, the USB adb serial) of the adb device
    /// linked to this phone for the enhanced tier; empty = not set up.
    pub adb_serial: String,
    /// Play the phone's audio on this PC (the `PhoneAudio` switch).
    pub phone_audio: bool,
    /// Use this phone's camera as the PC's webcam (the `Webcam` switch).
    pub webcam: bool,
    /// `front`, `back` or a Camera2 id.
    pub webcam_camera: String,
    /// Clockwise rotation of the picture: 0, 90, 180 or 270.
    pub webcam_rotation: u32,
    /// Mirror the picture horizontally.
    pub webcam_flip: bool,
    /// Zoom factor (1.0 = none).
    pub webcam_zoom: f64,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            blocked_packages: Vec::new(),
            sync_messages: true,
            sync_contacts: true,
            sync_photos: true,
            bt_address: String::new(),
            adb_serial: String::new(),
            phone_audio: false,
            webcam: false,
            webcam_camera: "back".into(),
            webcam_rotation: 0,
            webcam_flip: false,
            webcam_zoom: 1.0,
        }
    }
}

/// Clipboard sync directions (`ClipboardSync` on D-Bus).
pub const CLIPBOARD_MODES: &[&str] = &["off", "to_phone", "from_phone", "both"];

/// Daemon configuration.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Advertised name (defaults to the hostname).
    pub name: String,
    /// Publish mDNS + UDP beacons.
    pub discoverable: bool,
    /// Mirror phone notifications to the desktop notification server.
    pub show_desktop_notifications: bool,
    /// `host[:port]` entries dialled at start.
    pub manual_addresses: Vec<String>,
    /// TCP/UDP port (7360 unless you run several daemons on one host).
    pub port: u16,
    /// Where received files land; empty = `~/Downloads/Tether`.
    pub download_dir: String,
    /// Accept `FileOffer`s from paired devices without asking.
    pub auto_accept_files: bool,
    /// `off` / `to_phone` / `from_phone` / `both`.
    pub clipboard_sync: String,
    /// Copy a change of do not disturb from the desktop to the phones and
    /// from a phone to the desktop.
    pub dnd_sync: bool,
    /// Ask GitHub once a day whether a newer release exists (ADR-0023).
    pub update_check: bool,
    /// Post a desktop notification for new incoming messages.
    pub message_notifications: bool,
    /// Show the notifications of one phone app as one desktop notification
    /// while several of them are there.
    pub group_notifications_by_app: bool,
    /// Keep a "Send to <phone> using Tetheron" entry in the file manager's
    /// right-click menu for each paired phone.
    pub file_manager_entries: bool,
    /// Route call audio to the PC automatically when a call connects and
    /// the phone's Bluetooth hands-free link is up.
    pub call_audio_on_pc: bool,
    /// Cancel the echo of the caller's voice (PC speakers → PC microphone)
    /// while a call's audio is on the PC.
    pub call_echo_cancel: bool,
    /// Play a ringtone on the PC for incoming calls.
    pub call_ringtone: bool,
    /// Pause desktop MPRIS players while a call rings or is in progress.
    pub pause_media_on_call: bool,
    /// `private` (own adb server and key, default) or `shared` (the user's).
    pub adb_server: String,
    /// Port of the private adb server.
    pub adb_server_port: u16,
    /// adb binary; empty = search `PATH`.
    pub adb_path: String,
    /// Phone audio capture: `auto`, `output`, `playback` or `playback_dup`.
    pub phone_audio_source: String,
    /// Format of the virtual camera: `1280x720`, `640x480` or `1920x1080`.
    pub webcam_size: String,
    /// Frame rate of the virtual camera.
    pub webcam_fps: u32,
    /// Loopback device to feed; empty = the one labelled `Tether Phone Camera`.
    pub webcam_device: String,
    /// Per-device settings keyed by device id.
    pub devices: BTreeMap<String, DeviceConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            name: default_name(),
            discoverable: true,
            show_desktop_notifications: true,
            manual_addresses: Vec::new(),
            port: tether_proto::DEFAULT_PORT,
            download_dir: String::new(),
            auto_accept_files: true,
            clipboard_sync: "both".into(),
            dnd_sync: false,
            update_check: true,
            message_notifications: true,
            group_notifications_by_app: true,
            file_manager_entries: true,
            call_audio_on_pc: true,
            call_echo_cancel: true,
            call_ringtone: true,
            pause_media_on_call: true,
            adb_server: "private".into(),
            adb_server_port: crate::adb::PRIVATE_SERVER_PORT,
            adb_path: String::new(),
            phone_audio_source: "auto".into(),
            webcam_size: "1280x720".into(),
            webcam_fps: 30,
            webcam_device: String::new(),
            devices: BTreeMap::new(),
        }
    }
}

/// Hostname, or "Linux" when it cannot be determined.
pub fn default_name() -> String {
    hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| "Linux".to_string())
}

/// `~/Downloads/Tether`, honouring `XDG_DOWNLOAD_DIR` when set.
pub fn default_download_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("XDG_DOWNLOAD_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(d).join("Tether");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    home.join("Downloads").join("Tether")
}

impl Config {
    /// Whether notifications from `package` on `device` are blocked.
    pub fn is_blocked(&self, device: &str, package: &str) -> bool {
        self.devices
            .get(device)
            .is_some_and(|d| d.blocked_packages.iter().any(|p| p == package))
    }

    /// Per-device settings (defaults when absent).
    pub fn device(&self, device: &str) -> DeviceConfig {
        self.devices.get(device).cloned().unwrap_or_default()
    }

    /// Resolved download directory (`~` expanded, default applied).
    pub fn download_dir(&self) -> PathBuf {
        let raw = self.download_dir.trim();
        if raw.is_empty() {
            return default_download_dir();
        }
        if let Some(rest) = raw.strip_prefix("~/") {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp"));
            return home.join(rest);
        }
        PathBuf::from(raw)
    }

    /// Desktop → phone clipboard allowed.
    pub fn clipboard_to_phone(&self) -> bool {
        matches!(self.clipboard_sync.as_str(), "to_phone" | "both")
    }

    /// Phone → desktop clipboard allowed.
    pub fn clipboard_from_phone(&self) -> bool {
        matches!(self.clipboard_sync.as_str(), "from_phone" | "both")
    }
}

/// Config file with in-memory copy; every mutation is written back.
pub struct ConfigStore {
    path: PathBuf,
    cfg: Mutex<Config>,
}

impl ConfigStore {
    /// Load from `path`, creating a default file if missing.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let cfg = if path.exists() {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("read {}", path.display()))?;
            toml::from_str::<Config>(&text).with_context(|| format!("parse {}", path.display()))?
        } else {
            let cfg = Config::default();
            if let Err(e) = write(path, &cfg) {
                warn!("could not write default config {}: {e}", path.display());
            } else {
                info!("wrote default config to {}", path.display());
            }
            cfg
        };
        Ok(Self {
            path: path.to_path_buf(),
            cfg: Mutex::new(cfg),
        })
    }

    /// Snapshot.
    pub fn get(&self) -> Config {
        self.cfg.lock().map(|c| c.clone()).unwrap_or_default()
    }

    /// Mutate and persist.
    pub fn update<F: FnOnce(&mut Config)>(&self, f: F) {
        let snapshot = {
            let mut guard = match self.cfg.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            f(&mut guard);
            guard.clone()
        };
        if let Err(e) = write(&self.path, &snapshot) {
            warn!("could not save config {}: {e}", self.path.display());
        }
    }
}

fn write(path: &Path, cfg: &Config) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = toml::to_string_pretty(cfg)?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_devices() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let store = ConfigStore::load(&path).unwrap();
        assert!(path.exists());
        store.update(|c| {
            c.name = "Desk".into();
            c.devices
                .entry("ab".repeat(32))
                .or_default()
                .blocked_packages
                .push("com.spam".into());
            let d = c.devices.get_mut(&"ab".repeat(32)).unwrap();
            d.sync_photos = false;
            d.webcam = true;
            d.webcam_camera = "front".into();
            d.webcam_rotation = 270;
            d.webcam_zoom = 2.5;
        });
        let again = ConfigStore::load(&path).unwrap().get();
        assert_eq!(again.name, "Desk");
        assert!(again.is_blocked(&"ab".repeat(32), "com.spam"));
        assert!(!again.is_blocked(&"ab".repeat(32), "com.ok"));
        assert_eq!(again.port, 7360);
        let dc = again.device(&"ab".repeat(32));
        assert!(dc.sync_messages && dc.sync_contacts && !dc.sync_photos);
        assert!(dc.webcam && !dc.webcam_flip);
        assert_eq!(dc.webcam_camera, "front");
        assert_eq!((dc.webcam_rotation, dc.webcam_zoom), (270, 2.5));
        assert!(again.device("other").sync_photos);
        assert!(again.auto_accept_files && again.message_notifications);
        assert!(again.clipboard_to_phone() && again.clipboard_from_phone());
    }

    #[test]
    fn legacy_file_without_m2_keys_gets_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "name = \"Old\"\n[devices.abc]\nblocked_packages = [\"x\"]\n",
        )
        .unwrap();
        let cfg = ConfigStore::load(&path).unwrap().get();
        assert_eq!(cfg.name, "Old");
        assert_eq!(cfg.clipboard_sync, "both");
        assert!(cfg.device("abc").sync_messages);
        assert!(cfg.group_notifications_by_app);
        assert!(cfg.file_manager_entries);
        assert!(cfg.download_dir().ends_with("Downloads/Tether"));
        // Milestone 3 keys default on.
        assert!(cfg.call_audio_on_pc && cfg.call_ringtone && cfg.pause_media_on_call);
        assert!(cfg.device("abc").bt_address.is_empty());
        // Milestone 4 keys.
        assert_eq!(cfg.adb_server, "private");
        assert_eq!(cfg.adb_server_port, 5038);
        assert!(cfg.adb_path.is_empty());
        assert!(cfg.device("abc").adb_serial.is_empty());
        assert_eq!(cfg.phone_audio_source, "auto");
        assert!(!cfg.device("abc").phone_audio);
        // Milestone 4.3 keys.
        assert_eq!((cfg.webcam_size.as_str(), cfg.webcam_fps), ("1280x720", 30));
        assert!(cfg.webcam_device.is_empty());
        let dc = cfg.device("abc");
        assert!(!dc.webcam && !dc.webcam_flip);
        assert_eq!(dc.webcam_camera, "back");
        assert_eq!((dc.webcam_rotation, dc.webcam_zoom), (0, 1.0));
    }

    #[test]
    fn download_dir_expands_tilde() {
        let cfg = Config {
            download_dir: "~/Inbox".into(),
            ..Default::default()
        };
        assert!(cfg.download_dir().ends_with("Inbox"));
        assert!(!cfg.download_dir().to_string_lossy().contains('~'));
        let off = Config {
            clipboard_sync: "from_phone".into(),
            ..Default::default()
        };
        assert!(!off.clipboard_to_phone() && off.clipboard_from_phone());
    }
}
