// SPDX-License-Identifier: GPL-3.0-or-later
//! XDG base-directory resolution for Tether's files.

use std::path::{Path, PathBuf};

/// Locations of Tether's data, config and cache directories.
#[derive(Clone, Debug)]
pub struct Paths {
    /// `$XDG_DATA_HOME/tether`
    pub data_dir: PathBuf,
    /// `$XDG_CONFIG_HOME/tether`
    pub config_dir: PathBuf,
    /// `$XDG_CACHE_HOME/tether`
    pub cache_dir: PathBuf,
}

impl Paths {
    /// Resolve from the environment (`XDG_*_HOME`, falling back to the
    /// freedesktop defaults under `$HOME`).
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let xdg = |var: &str, default: &[&str]| -> PathBuf {
            match std::env::var_os(var).filter(|v| !v.is_empty()) {
                Some(v) => PathBuf::from(v),
                None => default.iter().fold(home.clone(), |p, s| p.join(s)),
            }
        };
        Self {
            data_dir: xdg("XDG_DATA_HOME", &[".local", "share"]).join("tether"),
            config_dir: xdg("XDG_CONFIG_HOME", &[".config"]).join("tether"),
            cache_dir: xdg("XDG_CACHE_HOME", &[".cache"]).join("tether"),
        }
    }

    /// Put everything under one root directory (used by tests).
    pub fn with_root(root: &Path) -> Self {
        Self {
            data_dir: root.join("data"),
            config_dir: root.join("config"),
            cache_dir: root.join("cache"),
        }
    }

    /// PKCS#8 PEM private key.
    pub fn identity_key(&self) -> PathBuf {
        self.data_dir.join("identity.key")
    }
    /// PEM certificate.
    pub fn identity_cert(&self) -> PathBuf {
        self.data_dir.join("identity.crt")
    }
    /// Trusted devices TOML.
    pub fn trusted_file(&self) -> PathBuf {
        self.data_dir.join("trusted.toml")
    }
    /// Icon / blob cache directory.
    pub fn blobs_dir(&self) -> PathBuf {
        self.cache_dir.join("blobs")
    }
    /// Daemon configuration file.
    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }
}
