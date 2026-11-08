// SPDX-License-Identifier: GPL-3.0-or-later
//! Content-addressed cache of small PNG blobs (notification icons).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::pairing::is_device_id;

/// `$XDG_CACHE_HOME/tether/blobs/<sha256>.png` plus a set of in-flight requests.
#[derive(Debug)]
pub struct BlobCache {
    dir: PathBuf,
    pending: Mutex<HashSet<String>>,
}

/// True if `hash` is a 64-char lowercase hex string (same shape as device ids).
pub fn is_hash(hash: &str) -> bool {
    is_device_id(hash)
}

impl BlobCache {
    /// Create the cache directory if needed.
    pub fn new(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            pending: Mutex::new(HashSet::new()),
        })
    }

    /// Path a blob with this hash would be stored at.
    pub fn path_for(&self, hash: &str) -> PathBuf {
        self.dir.join(format!("{hash}.png"))
    }

    /// Path if the blob is already cached.
    pub fn get(&self, hash: &str) -> Option<PathBuf> {
        if !is_hash(hash) {
            return None;
        }
        let p = self.path_for(hash);
        p.is_file().then_some(p)
    }

    /// Mark a hash as requested. Returns `false` if a request is already in flight.
    pub fn begin_request(&self, hash: &str) -> bool {
        self.pending
            .lock()
            .map(|mut p| p.insert(hash.to_string()))
            .unwrap_or(false)
    }

    /// Clear the in-flight marker.
    pub fn finish_request(&self, hash: &str) {
        if let Ok(mut p) = self.pending.lock() {
            p.remove(hash);
        }
    }

    /// Verify and store blob bytes. Returns the file path.
    pub fn store(&self, hash: &str, data: &[u8]) -> Result<PathBuf> {
        self.finish_request(hash);
        if !is_hash(hash) {
            return Err(Error::Protocol("blob hash is not 64 lowercase hex".into()));
        }
        let actual = hex::encode(Sha256::digest(data));
        if actual != hash {
            return Err(Error::Protocol(format!(
                "blob hash mismatch: expected {hash}, got {actual}"
            )));
        }
        let path = self.path_for(hash);
        let tmp = self.dir.join(format!(".{hash}.tmp"));
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_and_get() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BlobCache::new(dir.path()).unwrap();
        let data = b"\x89PNG\r\n\x1a\nhello";
        let hash = hex::encode(Sha256::digest(data));
        assert!(cache.get(&hash).is_none());
        assert!(cache.begin_request(&hash));
        assert!(!cache.begin_request(&hash));
        let p = cache.store(&hash, data).unwrap();
        assert_eq!(cache.get(&hash), Some(p.clone()));
        assert_eq!(std::fs::read(p).unwrap(), data);
        assert!(cache.store(&hash, b"other").is_err());
        assert!(cache.store("../evil", data).is_err());
    }
}
