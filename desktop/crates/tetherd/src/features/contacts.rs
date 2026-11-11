// SPDX-License-Identifier: GPL-3.0-or-later
//! Contacts: delta sync keyed by `(uid, version)`, vCard parsing, photo
//! files and name resolution with normalised phone-number comparison.

use std::path::PathBuf;
use std::sync::Arc;

use tether_proto::v1::{self as pb};
use tracing::{debug, info, warn};

use super::{device_signal, lock, DeviceState, Features};
use crate::db::{ContactRow, Db};
use crate::features::vcard::parse_vcard;

/// Digits of a phone number (leading `+` and punctuation removed). Inputs
/// without digits (alphanumeric sender ids) are returned trimmed and lowercased.
pub fn normalize_phone(s: &str) -> String {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        s.trim().to_ascii_lowercase()
    } else {
        digits
    }
}

/// Whether two addresses denote the same phone number: equal after
/// normalisation, or (when one side carries a country code or trunk prefix)
/// equal in their last 9–10 digits.
pub fn phones_match(a: &str, b: &str) -> bool {
    let na = normalize_phone(a);
    let nb = normalize_phone(b);
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if na == nb {
        return true;
    }
    let is_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !is_digits(&na) || !is_digits(&nb) {
        return false;
    }
    let k = na.len().min(nb.len());
    if k < 9 {
        return false;
    }
    let n = k.min(10);
    na[na.len() - n..] == nb[nb.len() - n..]
}

/// In-memory lookup index over the cached contacts.
#[derive(Clone, Debug, Default)]
pub struct ContactsIndex {
    entries: Vec<IndexEntry>,
    /// A `ContactsRequest` is outstanding.
    pub syncing: bool,
}

#[derive(Clone, Debug)]
struct IndexEntry {
    uid: String,
    display_name: String,
    photo_path: String,
    phones: Vec<String>,
    emails: Vec<String>,
}

/// Result of a lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// Contact uid.
    pub uid: String,
    /// Display name.
    pub display_name: String,
    /// Cached photo or `""`.
    pub photo_path: String,
}

impl ContactsIndex {
    /// Build from the database.
    pub fn build(db: &Db) -> Self {
        let entries = db
            .contacts()
            .unwrap_or_default()
            .into_iter()
            .map(|c| IndexEntry {
                uid: c.uid,
                display_name: c.display_name,
                photo_path: c.photo_path,
                phones: c.phones.iter().map(|(_, n)| n.clone()).collect(),
                emails: c
                    .emails
                    .iter()
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .collect(),
            })
            .collect();
        Self {
            entries,
            syncing: false,
        }
    }

    /// Resolve a phone number or email address.
    pub fn lookup(&self, address: &str) -> Option<Resolved> {
        let addr = address.trim();
        if addr.is_empty() {
            return None;
        }
        let hit = if addr.contains('@') {
            let lower = addr.to_ascii_lowercase();
            self.entries.iter().find(|e| e.emails.contains(&lower))
        } else {
            self.entries
                .iter()
                .find(|e| e.phones.iter().any(|p| phones_match(p, addr)))
        }?;
        Some(Resolved {
            uid: hit.uid.clone(),
            display_name: hit.display_name.clone(),
            photo_path: hit.photo_path.clone(),
        })
    }

    /// Name for one address (falls back to the address itself).
    pub fn name_for(&self, address: &str) -> String {
        self.lookup(address)
            .map(|r| r.display_name)
            .unwrap_or_else(|| address.to_string())
    }

    /// Names of several addresses joined with `, ` (falls back to the numbers).
    pub fn names_for(&self, addresses: &[String]) -> String {
        addresses
            .iter()
            .map(|a| self.name_for(a))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Photo of the first address that resolves to a contact.
    pub fn photo_for(&self, addresses: &[String]) -> String {
        addresses
            .iter()
            .filter_map(|a| self.lookup(a))
            .map(|r| r.photo_path)
            .find(|p| !p.is_empty())
            .unwrap_or_default()
    }
}

fn photo_path(dir: &std::path::Path, uid: &str, ext: &str) -> PathBuf {
    let safe: String = uid
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    dir.join(format!("{safe}.{ext}"))
}

impl Features {
    /// Send `ContactsRequest{known}` (no-op without the capability or while one is pending).
    pub async fn start_contacts_sync(&self, dev: &Arc<DeviceState>) {
        if !self.active(&dev.id, "contacts") {
            return;
        }
        if !self.ctx.config.get().device(&dev.id).sync_contacts {
            return;
        }
        {
            let mut idx = lock(&dev.contacts);
            if idx.syncing {
                debug!("contacts sync already in flight for {}", &dev.id[..8]);
                return;
            }
            idx.syncing = true;
        }
        let known: Vec<pb::KnownContact> = dev
            .db()
            .known_contacts()
            .unwrap_or_default()
            .into_iter()
            .map(|(uid, version)| pb::KnownContact { uid, version })
            .collect();
        info!(
            "requesting contacts from {} ({} known)",
            &dev.id[..8],
            known.len()
        );
        if let Err(e) = self.ctx.core.request_contacts(&dev.id, known) {
            warn!("ContactsRequest to {} failed: {e}", &dev.id[..8]);
            lock(&dev.contacts).syncing = false;
        }
    }

    /// Apply a `ContactsDelta` frame; rebuild the index and signal on `complete`.
    pub async fn on_contacts_delta(&self, dev: &Arc<DeviceState>, delta: &pb::ContactsDelta) {
        let photos_dir = dev.cache_subdir("contacts");
        let mut changed = 0usize;
        {
            let db = dev.db();
            for up in &delta.upserts {
                if up.uid.is_empty() {
                    continue;
                }
                let card = parse_vcard(&up.vcard);
                let mut photo = String::new();
                match &card.photo {
                    Some((bytes, ext)) => {
                        let p = photo_path(&photos_dir, &up.uid, ext);
                        match std::fs::write(&p, bytes) {
                            Ok(()) => photo = p.to_string_lossy().into_owned(),
                            Err(e) => warn!("cannot write contact photo {}: {e}", p.display()),
                        }
                    }
                    None => {
                        for ext in ["jpg", "png"] {
                            let _ = std::fs::remove_file(photo_path(&photos_dir, &up.uid, ext));
                        }
                    }
                }
                let row = ContactRow {
                    uid: up.uid.clone(),
                    version: up.version,
                    display_name: card.display_name(),
                    phones: card.phones.clone(),
                    emails: card.emails.clone(),
                    photo_path: photo,
                    starred: card.starred,
                };
                if let Err(e) = db.upsert_contact(&row) {
                    warn!("contact {} not stored: {e:#}", up.uid);
                } else {
                    changed += 1;
                }
            }
            for uid in &delta.deleted {
                match db.delete_contact(uid) {
                    Ok(Some(photo)) => {
                        if !photo.is_empty() {
                            let _ = std::fs::remove_file(&photo);
                        }
                        changed += 1;
                    }
                    Ok(None) => {}
                    Err(e) => warn!("contact {uid} not deleted: {e:#}"),
                }
            }
        }
        if delta.complete {
            let rebuilt = ContactsIndex::build(&dev.db());
            {
                let mut idx = lock(&dev.contacts);
                *idx = rebuilt;
                idx.syncing = false;
            }
            info!(
                "contacts of {} synced ({} changed, {} deleted)",
                &dev.id[..8],
                delta.upserts.len(),
                delta.deleted.len()
            );
            device_signal!(self, &dev.id, contacts_changed());
            // Names in the thread list may have changed.
            device_signal!(self, &dev.id, conversations_changed());
        } else if changed > 0 {
            debug!(
                "partial contacts delta from {}: {changed} rows",
                &dev.id[..8]
            );
        }
    }

    /// All cached contacts sorted by display name.
    pub fn contacts(&self, dev: &DeviceState) -> Vec<ContactRow> {
        dev.db().contacts().unwrap_or_default()
    }

    /// Full contact row for an address, if any.
    pub fn lookup_contact(&self, dev: &DeviceState, address: &str) -> Option<ContactRow> {
        let uid = lock(&dev.contacts).lookup(address)?.uid;
        dev.db()
            .contacts()
            .unwrap_or_default()
            .into_iter()
            .find(|c| c.uid == uid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalisation() {
        assert_eq!(normalize_phone("+1 (555) 010-2000"), "15550102000");
        assert_eq!(normalize_phone(" 555.010.2000 "), "5550102000");
        assert_eq!(normalize_phone("AX-HDFCBK"), "ax-hdfcbk");
        assert_eq!(normalize_phone(""), "");
    }

    #[test]
    fn matching_with_country_codes() {
        assert!(phones_match("+1 555 010 2000", "5550102000"));
        assert!(
            phones_match("+91 98765 43210", "09876543210"),
            "trunk 0 vs +91"
        );
        assert!(phones_match("+44 7911 123456", "07911 123456"));
        assert!(phones_match("(555) 010-2000", "555-010-2000"));
        assert!(!phones_match("+1 555 010 2000", "5550102001"));
        assert!(
            !phones_match("12345", "012345"),
            "short codes must match exactly"
        );
        assert!(phones_match("12345", "12345"));
        assert!(phones_match("AX-HDFCBK", "ax-hdfcbk"));
        assert!(!phones_match("AX-HDFCBK", "5550102000"));
        assert!(!phones_match("", "5550102000"));
    }

    #[test]
    fn index_lookup_and_names() {
        let db = Db::open_memory().unwrap();
        db.upsert_contact(&ContactRow {
            uid: "u1".into(),
            version: 1,
            display_name: "Alice".into(),
            phones: vec![("mobile".into(), "+1 555 010 2000".into())],
            emails: vec![("home".into(), "Alice@Example.org".into())],
            photo_path: "/p/a.jpg".into(),
            starred: false,
        })
        .unwrap();
        let idx = ContactsIndex::build(&db);
        assert_eq!(idx.lookup("5550102000").unwrap().display_name, "Alice");
        assert_eq!(idx.lookup("alice@example.org").unwrap().uid, "u1");
        assert!(idx.lookup("5550109999").is_none());
        assert_eq!(
            idx.names_for(&["+15550102000".into(), "+15550109999".into()]),
            "Alice, +15550109999"
        );
        assert_eq!(
            idx.photo_for(&["+15550109999".into(), "5550102000".into()]),
            "/p/a.jpg"
        );
    }
}
