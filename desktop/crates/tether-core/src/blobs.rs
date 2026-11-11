// SPDX-License-Identifier: GPL-3.0-or-later
//! Content-addressed cache of small blobs (notification icons, album art).
//! Files are named `<sha256>.<ext>` with the extension derived from the blob's
//! mime type (`png` when unknown, which is what M1 icons always are).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::pairing::is_device_id;

/// `$XDG_CACHE_HOME/tether/blobs/<sha256>.<ext>` plus a set of in-flight requests.
#[derive(Debug)]
pub struct BlobCache {
    dir: PathBuf,
    pending: Mutex<HashSet<String>>,
}

/// True if `hash` is a 64-char lowercase hex string (same shape as device ids).
pub fn is_hash(hash: &str) -> bool {
    is_device_id(hash)
}

/// Extensions a cached blob may have, in lookup order.
const EXTENSIONS: &[&str] = &["png", "jpg", "webp", "gif", "bin"];

/// File extension for an image mime type (`png` when unknown or empty).
pub fn extension_for_mime(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/png" | "" => "png",
        _ => "bin",
    }
}

/// Mime type for a cached blob path, from its extension.
pub fn mime_for_path(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bin") => "application/octet-stream",
        _ => "image/png",
    }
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

    /// Path a PNG blob with this hash would be stored at.
    pub fn path_for(&self, hash: &str) -> PathBuf {
        self.path_for_mime(hash, "image/png")
    }

    /// Path a blob with this hash and mime type would be stored at.
    pub fn path_for_mime(&self, hash: &str, mime: &str) -> PathBuf {
        self.dir
            .join(format!("{hash}.{}", extension_for_mime(mime)))
    }

    /// Path if the blob is already cached (any known extension).
    pub fn get(&self, hash: &str) -> Option<PathBuf> {
        if !is_hash(hash) {
            return None;
        }
        EXTENSIONS
            .iter()
            .map(|ext| self.dir.join(format!("{hash}.{ext}")))
            .find(|p| p.is_file())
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

    /// Verify and store PNG blob bytes. Returns the file path.
    pub fn store(&self, hash: &str, data: &[u8]) -> Result<PathBuf> {
        self.store_with_mime(hash, data, "image/png")
    }

    /// Verify and store blob bytes with the extension matching `mime`.
    pub fn store_with_mime(&self, hash: &str, data: &[u8], mime: &str) -> Result<PathBuf> {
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
        let path = self.path_for_mime(hash, mime);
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

    #[test]
    fn jpeg_keeps_its_extension() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BlobCache::new(dir.path()).unwrap();
        let data = b"\xff\xd8\xff\xe0 jpeg";
        let hash = hex::encode(Sha256::digest(data));
        let p = cache.store_with_mime(&hash, data, "image/jpeg").unwrap();
        assert!(p.ends_with(format!("{hash}.jpg")));
        assert_eq!(cache.get(&hash), Some(p.clone()));
        assert_eq!(mime_for_path(&p), "image/jpeg");
        assert_eq!(extension_for_mime("image/PNG"), "png");
        assert_eq!(extension_for_mime(""), "png");
        assert_eq!(extension_for_mime("application/x-foo"), "bin");
    }
}
