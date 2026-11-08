// SPDX-License-Identifier: GPL-3.0-or-later
//! Persistent store of paired ("trusted") devices.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// One paired device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedDevice {
    /// Device id (64 lowercase hex).
    pub id: String,
    /// Name at pairing time.
    pub name: String,
    /// `desktop` / `phone` / `tablet` / `unknown`.
    pub kind: String,
    /// The peer's certificate as PEM.
    pub cert_pem: String,
    /// Unix milliseconds.
    pub paired_at: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct TrustFile {
    #[serde(default, rename = "device")]
    devices: Vec<TrustedDevice>,
}

/// `trusted.toml` loaded in memory.
#[derive(Debug)]
pub struct TrustStore {
    path: PathBuf,
    devices: Vec<TrustedDevice>,
}

impl TrustStore {
    /// Load the store from `path`; a missing file yields an empty store.
    pub fn load(path: &Path) -> Result<Self> {
        let devices = if path.exists() {
            let text = fs::read_to_string(path)?;
            let file: TrustFile = toml::from_str(&text)
                .map_err(|e| Error::Trust(format!("parse {}: {e}", path.display())))?;
            file.devices
        } else {
            Vec::new()
        };
        Ok(Self {
            path: path.to_path_buf(),
            devices,
        })
    }

    /// Write the store to disk (mode 0600).
    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = TrustFile {
            devices: self.devices.clone(),
        };
        let text = toml::to_string_pretty(&file).map_err(|e| Error::Trust(e.to_string()))?;
        let tmp = self.path.with_extension("toml.tmp");
        {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(text.as_bytes())?;
        }
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    /// Look up a device by id.
    pub fn get(&self, id: &str) -> Option<&TrustedDevice> {
        self.devices.iter().find(|d| d.id == id)
    }

    /// Whether `id` is trusted.
    pub fn contains(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    /// All trusted devices.
    pub fn all(&self) -> &[TrustedDevice] {
        &self.devices
    }

    /// Insert or replace a device and persist.
    pub fn insert(&mut self, device: TrustedDevice) -> Result<()> {
        self.devices.retain(|d| d.id != device.id);
        self.devices.push(device);
        self.save()
    }

    /// Remove a device and persist. Returns whether it existed.
    pub fn remove(&mut self, id: &str) -> Result<bool> {
        let before = self.devices.len();
        self.devices.retain(|d| d.id != id);
        let removed = self.devices.len() != before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trusted.toml");
        let mut store = TrustStore::load(&path).unwrap();
        assert!(store.all().is_empty());
        store
            .insert(TrustedDevice {
                id: "ab".repeat(32),
                name: "Phone".into(),
                kind: "phone".into(),
                cert_pem: "-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n".into(),
                paired_at: 42,
            })
            .unwrap();
        let again = TrustStore::load(&path).unwrap();
        assert_eq!(again.all().len(), 1);
        assert!(again.contains(&"ab".repeat(32)));
        let mut again = again;
        assert!(again.remove(&"ab".repeat(32)).unwrap());
        assert!(!TrustStore::load(&path).unwrap().contains(&"ab".repeat(32)));
    }
}
