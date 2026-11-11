// SPDX-License-Identifier: GPL-3.0-or-later
//! Photos: an on-demand media index in SQLite, cached thumbnails, originals
//! fetched over `MEDIA` streams and two-step deletion.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tether_core::streams::{sanitize_name, unique_path};
use tether_core::ExpectedStream;
use tether_proto::v1::{self as pb};
use tracing::{debug, info, warn};

use super::{device_signal, extension_for_mime, lock, DeviceState, Features};
use crate::db::media_kind_from_str;
use crate::dbus::dicts::{media_item_dict, Dict};

/// Page size requested from the phone (its cap).
const PHONE_PAGE: u32 = 500;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct QueryKey {
    kind: String,
    album: String,
}

#[derive(Clone, Debug, Default)]
struct QueryState {
    fetched: bool,
    more: bool,
    oldest_ms: u64,
    in_flight: bool,
}

/// Gallery bookkeeping of one device.
#[derive(Default)]
pub struct PhotosState {
    /// `request_id` → query it answers.
    queries: HashMap<String, QueryKey>,
    states: HashMap<QueryKey, QueryState>,
    thumbs_pending: HashSet<(String, u32)>,
    /// `MediaFetch.request_id` → media id.
    fetches: HashMap<String, String>,
    /// `MediaDelete.request_id`s awaiting a result.
    deletes: HashSet<String>,
}

fn normalise_kind(kind: &str) -> String {
    match kind {
        "image" | "video" | "screenshot" => kind.to_string(),
        _ => "all".to_string(),
    }
}

fn thumb_candidates(dir: &Path, id: &str, max_px: u32) -> Vec<PathBuf> {
    let base = format!("{}-{max_px}", sanitize_name(id));
    ["jpg", "png", "webp"]
        .iter()
        .map(|ext| dir.join(format!("{base}.{ext}")))
        .collect()
}

impl Features {
    fn query_phone(&self, dev: &Arc<DeviceState>, key: &QueryKey, before_ms: u64) {
        if !self.active(&dev.id, "photos") {
            return;
        }
        if !self.ctx.config.get().device(&dev.id).sync_photos {
            return;
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        {
            let mut st = lock(&dev.photos);
            let qs = st.states.entry(key.clone()).or_default();
            if qs.in_flight {
                return;
            }
            qs.in_flight = true;
            st.queries.insert(request_id.clone(), key.clone());
        }
        debug!(
            "MediaQuery {request_id} kind={} album={:?} before={before_ms}",
            key.kind, key.album
        );
        if let Err(e) = self.ctx.core.media_query(
            &dev.id,
            pb::MediaQuery {
                request_id: request_id.clone(),
                kind: media_kind_from_str(&key.kind) as i32,
                limit: PHONE_PAGE,
                before_ms,
                album: key.album.clone(),
            },
        ) {
            warn!("MediaQuery failed: {e}");
            let mut st = lock(&dev.photos);
            st.queries.remove(&request_id);
            if let Some(qs) = st.states.get_mut(key) {
                qs.in_flight = false;
            }
        }
    }

    /// Items from the index, triggering phone queries for missing pages.
    pub fn media_items(
        &self,
        dev: &Arc<DeviceState>,
        kind: &str,
        limit: u32,
        before_ms: u64,
        album: &str,
    ) -> (Vec<Dict>, bool) {
        let key = QueryKey {
            kind: normalise_kind(kind),
            album: album.to_string(),
        };
        let limit = if limit == 0 { 200 } else { limit.min(5000) };
        let rows = dev
            .db()
            .media_items(&key.kind, limit, before_ms, album)
            .unwrap_or_default();
        let state = lock(&dev.photos)
            .states
            .get(&key)
            .cloned()
            .unwrap_or_default();
        if !state.fetched {
            self.query_phone(dev, &key, 0);
        } else if rows.len() < limit as usize && state.more {
            self.query_phone(dev, &key, state.oldest_ms);
        }
        let more = rows.len() as u32 >= limit || state.more || !state.fetched;
        (rows.iter().map(media_item_dict).collect(), more)
    }

    /// `MediaItems` answer.
    pub async fn on_media_items(&self, dev: &Arc<DeviceState>, items: &pb::MediaItems) {
        let key = lock(&dev.photos).queries.remove(&items.request_id);
        {
            let db = dev.db();
            for it in &items.items {
                if it.id.is_empty() {
                    continue;
                }
                if let Err(e) = db.upsert_media_item(it) {
                    warn!("media item {} not stored: {e:#}", it.id);
                }
            }
        }
        let oldest = items.items.iter().map(|i| i.date_ms).min();
        if let Some(key) = key {
            let mut st = lock(&dev.photos);
            let qs = st.states.entry(key).or_default();
            qs.fetched = true;
            qs.in_flight = false;
            qs.more = items.more && !items.items.is_empty();
            if let Some(o) = oldest {
                qs.oldest_ms = if qs.oldest_ms == 0 {
                    o
                } else {
                    qs.oldest_ms.min(o)
                };
            }
        }
        info!(
            "{} media items from {} (more={})",
            items.items.len(),
            &dev.id[..8],
            items.more
        );
        device_signal!(self, &dev.id, media_items_changed());
    }

    /// Album names from the index.
    pub fn albums(&self, dev: &DeviceState) -> Vec<String> {
        dev.db().albums().unwrap_or_default()
    }

    /// Cached thumbnail path, or `""` after requesting it (`ThumbnailReady` follows).
    pub fn request_thumbnail(
        &self,
        dev: &Arc<DeviceState>,
        id: &str,
        max_px: u32,
    ) -> anyhow::Result<String> {
        if id.is_empty() {
            anyhow::bail!("empty id");
        }
        let max_px = max_px.clamp(64, 1024);
        let dir = dev.cache_subdir("thumbs");
        if let Some(p) = thumb_candidates(&dir, id, max_px)
            .into_iter()
            .find(|p| p.is_file())
        {
            return Ok(p.to_string_lossy().into_owned());
        }
        if !self.active(&dev.id, "photos") {
            anyhow::bail!("device is not connected or does not support photos");
        }
        if !lock(&dev.photos)
            .thumbs_pending
            .insert((id.to_string(), max_px))
        {
            return Ok(String::new());
        }
        if let Err(e) = self.ctx.core.request_thumbnail(&dev.id, id, max_px) {
            lock(&dev.photos)
                .thumbs_pending
                .remove(&(id.to_string(), max_px));
            return Err(e.into());
        }
        Ok(String::new())
    }

    /// `Thumbnail` answer: write the cache file and signal.
    pub async fn on_thumbnail(&self, dev: &Arc<DeviceState>, t: &pb::Thumbnail) {
        lock(&dev.photos)
            .thumbs_pending
            .remove(&(t.id.clone(), t.max_px));
        if t.not_found || t.data.is_empty() {
            device_signal!(self, &dev.id, thumbnail_ready(t.id.clone(), String::new()));
            return;
        }
        if t.data.len() > 256 * 1024 {
            warn!("thumbnail {} exceeds 256 KiB; ignored", t.id);
            device_signal!(self, &dev.id, thumbnail_ready(t.id.clone(), String::new()));
            return;
        }
        let ext = match extension_for_mime(&t.mime) {
            "bin" => "jpg",
            e => e,
        };
        let path =
            dev.cache_subdir("thumbs")
                .join(format!("{}-{}.{ext}", sanitize_name(&t.id), t.max_px));
        let tmp = path.with_extension(format!("{ext}.tmp"));
        let result = std::fs::write(&tmp, &t.data).and_then(|_| std::fs::rename(&tmp, &path));
        let path_str = match result {
            Ok(()) => {
                let s = path.to_string_lossy().into_owned();
                let _ = dev.db().set_thumb_path(&t.id, &s);
                s
            }
            Err(e) => {
                warn!("cannot write thumbnail {}: {e}", path.display());
                let _ = std::fs::remove_file(&tmp);
                String::new()
            }
        };
        device_signal!(self, &dev.id, thumbnail_ready(t.id.clone(), path_str));
    }

    /// Download an original into the cache. Returns the request id.
    pub fn fetch_media(&self, dev: &Arc<DeviceState>, id: &str) -> anyhow::Result<String> {
        let row = dev
            .db()
            .media_item(id)?
            .ok_or_else(|| anyhow::anyhow!("unknown media item {id}"))?;
        if !self.active(&dev.id, "photos") || !self.ctx.core.peer_has_capability(&dev.id, "streams")
        {
            anyhow::bail!("device is not connected or does not support photos");
        }
        let name = if row.name.is_empty() {
            format!("{}.{}", sanitize_name(id), extension_for_mime(&row.mime))
        } else {
            sanitize_name(&row.name)
        };
        let dest = unique_path(&dev.cache_subdir("media").join(name));
        let request_id = uuid::Uuid::new_v4().to_string();
        self.ctx.core.expect_stream(
            &dev.id,
            ExpectedStream {
                ref_id: request_id.clone(),
                index: 0,
                expected_size: row.size,
                dest,
            },
        );
        if let Err(e) = self.ctx.core.media_fetch(&dev.id, &request_id, id) {
            self.ctx.core.forget_transfer(&dev.id, &request_id);
            return Err(e.into());
        }
        lock(&dev.photos)
            .fetches
            .insert(request_id.clone(), id.to_string());
        Ok(request_id)
    }

    /// Inbound stream finished; `true` if it was a media fetch.
    pub async fn photos_on_stream_finished(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
        path: Option<&Path>,
        error: Option<&str>,
    ) -> bool {
        let Some(id) = lock(&dev.photos).fetches.remove(ref_id) else {
            return false;
        };
        let p = match (path, error) {
            (Some(p), None) => p.to_string_lossy().into_owned(),
            (_, e) => {
                warn!("media fetch {ref_id} failed: {}", e.unwrap_or("unknown"));
                String::new()
            }
        };
        device_signal!(self, &dev.id, media_fetched(ref_id.to_string(), id, p));
        true
    }

    /// Peer cancelled; `true` if it was a media fetch.
    pub async fn photos_on_transfer_cancelled(&self, dev: &Arc<DeviceState>, ref_id: &str) -> bool {
        let Some(id) = lock(&dev.photos).fetches.remove(ref_id) else {
            return false;
        };
        device_signal!(
            self,
            &dev.id,
            media_fetched(ref_id.to_string(), id, String::new())
        );
        true
    }

    /// `MediaDelete`. Returns the request id.
    pub fn delete_media(&self, dev: &Arc<DeviceState>, ids: Vec<String>) -> anyhow::Result<String> {
        let ids: Vec<String> = ids.into_iter().filter(|i| !i.is_empty()).collect();
        if ids.is_empty() {
            anyhow::bail!("no ids");
        }
        if !self.active(&dev.id, "photos") {
            anyhow::bail!("device is not connected or does not support photos");
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        self.ctx.core.media_delete(&dev.id, &request_id, ids)?;
        lock(&dev.photos).deletes.insert(request_id.clone());
        Ok(request_id)
    }

    /// `MediaDeleteResult` (possibly the first of two).
    pub async fn on_media_delete_result(&self, dev: &Arc<DeviceState>, r: &pb::MediaDeleteResult) {
        if !r.needs_confirmation {
            lock(&dev.photos).deletes.remove(&r.request_id);
        }
        if !r.deleted.is_empty() {
            let _ = dev.db().delete_media_items(&r.deleted);
        }
        device_signal!(
            self,
            &dev.id,
            media_deleted(
                r.request_id.clone(),
                r.deleted.clone(),
                r.failed.clone(),
                r.needs_confirmation
            )
        );
        if !r.deleted.is_empty() {
            device_signal!(self, &dev.id, media_items_changed());
        }
    }

    /// `MediaChanged`: refresh the newest page of every query seen so far.
    pub async fn on_media_changed(&self, dev: &Arc<DeviceState>) {
        let keys: Vec<QueryKey> = {
            let mut st = lock(&dev.photos);
            for qs in st.states.values_mut() {
                qs.fetched = false;
            }
            st.states.keys().cloned().collect()
        };
        if keys.is_empty() {
            device_signal!(self, &dev.id, media_items_changed());
            return;
        }
        for k in keys {
            self.query_phone(dev, &k, 0);
        }
    }

    /// Re-validate the index on connect.
    pub async fn photos_on_connected(&self, dev: &Arc<DeviceState>) {
        if !self.active(&dev.id, "photos") {
            return;
        }
        let keys: Vec<QueryKey> = {
            let mut st = lock(&dev.photos);
            for qs in st.states.values_mut() {
                qs.in_flight = false;
            }
            st.states.keys().cloned().collect()
        };
        for k in keys {
            self.query_phone(dev, &k, 0);
        }
    }

    /// Drop in-flight bookkeeping on disconnect.
    pub async fn photos_on_disconnected(&self, dev: &Arc<DeviceState>) {
        let (fetches, thumbs) = {
            let mut st = lock(&dev.photos);
            st.queries.clear();
            for qs in st.states.values_mut() {
                qs.in_flight = false;
            }
            st.deletes.clear();
            let fetches: Vec<(String, String)> = st.fetches.drain().collect();
            let thumbs: Vec<(String, u32)> = st.thumbs_pending.drain().collect();
            (fetches, thumbs)
        };
        for (rid, id) in fetches {
            device_signal!(self, &dev.id, media_fetched(rid, id, String::new()));
        }
        for (id, _) in thumbs {
            device_signal!(self, &dev.id, thumbnail_ready(id, String::new()));
        }
    }
}
