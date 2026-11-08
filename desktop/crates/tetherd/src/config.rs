// SPDX-License-Identifier: GPL-3.0-or-later
//! `$XDG_CONFIG_HOME/tether/config.toml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// Per-device settings.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DeviceConfig {
    /// Android package names whose notifications are not mirrored.
    pub blocked_packages: Vec<String>,
}

/// Daemon configuration.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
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

impl Config {
    /// Whether notifications from `package` on `device` are blocked.
    pub fn is_blocked(&self, device: &str, package: &str) -> bool {
        self.devices
            .get(device)
            .is_some_and(|d| d.blocked_packages.iter().any(|p| p == package))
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
        });
        let again = ConfigStore::load(&path).unwrap().get();
        assert_eq!(again.name, "Desk");
        assert!(again.is_blocked(&"ab".repeat(32), "com.spam"));
        assert!(!again.is_blocked(&"ab".repeat(32), "com.ok"));
        assert_eq!(again.port, 7360);
    }
}
