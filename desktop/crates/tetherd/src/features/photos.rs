// SPDX-License-Identifier: GPL-3.0-or-later
//! Photos: an on-demand media index in SQLite, cached thumbnails, originals
//! fetched over `MEDIA` streams and two-step deletion.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use tether_core::streams::{sanitize_name, unique_path, WHOLE_TRANSFER};
use tether_core::ExpectedStream;
use tether_proto::v1::{self as pb};
use tokio::sync::{mpsc, Semaphore};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use super::{device_signal, extension_for_mime, lock, DeviceState, Features};
use crate::db::media_kind_from_str;
use crate::dbus::dicts::{media_item_dict, put, Dict};
use crate::dbus::short_id;

/// Page size requested from the phone (its cap).
const PHONE_PAGE: u32 = 500;

/// Originals requested from one phone at a time (`FetchMedia` and
/// `SaveMedia` together). One below the stream cap per peer, so a file
/// transfer or an attachment still starts while a bulk save runs.
const FETCH_SLOTS: usize = 3;
/// A fetch that makes no progress for this long is given up.
const FETCH_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Most items of one `SaveMedia` call.
const SAVE_MAX_ITEMS: usize = 10_000;
/// Save jobs of one device running at a time.
const SAVE_MAX_JOBS: usize = 4;
/// Finished save jobs whose result stays readable.
const SAVE_KEEP_FINISHED: usize = 8;
/// Shortest time between two `MediaSaveProgress` signals of a job.
const SAVE_PROGRESS_INTERVAL: Duration = Duration::from_millis(200);
/// Originals in the cache are removed this long after they were fetched.
const MEDIA_CACHE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
/// Longest file name written by a save, in bytes (leaves room for ` (N)`).
const SAVE_NAME_MAX_BYTES: usize = 200;

/// What a pending `MediaFetch` reports to the task waiting for it.
#[derive(Debug)]
enum FetchEvent {
    /// Bytes received so far.
    Progress(u64),
    /// The stream ended: the file, or why there is none.
    Done(Result<PathBuf, String>),
}

struct Fetch {
    tx: mpsc::UnboundedSender<FetchEvent>,
}

/// One `SaveMedia` call: progress while it runs, the result afterwards.
pub struct SaveJob {
    directory: PathBuf,
    total: u32,
    /// `(media id, path)` of every file written.
    saved: Vec<(String, String)>,
    /// `(media id, reason)` of every item that could not be saved.
    errors: Vec<(String, String)>,
    /// Name of an item being fetched.
    current: String,
    bytes_done: u64,
    bytes_total: u64,
    /// `running`, `done` or `cancelled`.
    state: &'static str,
    cancel: CancellationToken,
}

/// The numbers of a `MediaSaveProgress` signal.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SaveProgress {
    done: u32,
    total: u32,
    failed: u32,
    bytes_done: u64,
    bytes_total: u64,
    current: String,
}

impl SaveJob {
    fn new(directory: PathBuf, total: u32, bytes_total: u64) -> Self {
        Self {
            directory,
            total,
            saved: Vec::new(),
            errors: Vec::new(),
            current: String::new(),
            bytes_done: 0,
            bytes_total,
            state: "running",
            cancel: CancellationToken::new(),
        }
    }

    fn progress(&self) -> SaveProgress {
        SaveProgress {
            done: self.saved.len() as u32,
            total: self.total,
            failed: self.errors.len() as u32,
            bytes_done: self.bytes_done.min(self.bytes_total),
            bytes_total: self.bytes_total,
            current: self.current.clone(),
        }
    }

    /// An item ended. `received` is what arrived of it, `size` what the
    /// index said it has.
    fn item_finished(
        &mut self,
        id: &str,
        result: &Result<PathBuf, String>,
        received: u64,
        size: u64,
    ) {
        match result {
            Ok(path) => {
                self.saved
                    .push((id.to_string(), path.to_string_lossy().into_owned()));
                // The index may be off: count the item as exactly its share.
                self.bytes_done = self
                    .bytes_done
                    .saturating_sub(received)
                    .saturating_add(size);
            }
            Err(e) => {
                self.errors.push((id.to_string(), e.clone()));
                // A failed item is no longer part of what is to come.
                self.bytes_done = self.bytes_done.saturating_sub(received);
                self.bytes_total = self.bytes_total.saturating_sub(size);
            }
        }
    }

    fn dict(&self, job: &str) -> Dict {
        let mut m = Dict::new();
        put(&mut m, "job", job.to_string());
        put(
            &mut m,
            "directory",
            self.directory.to_string_lossy().into_owned(),
        );
        put(&mut m, "state", self.state);
        let p = self.progress();
        put(&mut m, "total", p.total);
        put(&mut m, "done", p.done);
        put(&mut m, "failed", p.failed);
        put(&mut m, "bytes_done", p.bytes_done);
        put(&mut m, "bytes_total", p.bytes_total);
        put(&mut m, "current", p.current);
        put(&mut m, "saved", self.saved.clone());
        put(&mut m, "errors", self.errors.clone());
        m
    }
}

/// A file name from the phone as a name that is safe to create in a
/// directory of the user's: no path separators, no `..`, no leading dot,
/// no control characters, at most [`SAVE_NAME_MAX_BYTES`] bytes (the
/// extension survives the cut).
pub fn safe_file_name(raw: &str, id: &str, mime: &str) -> String {
    // Like `sanitize_name`, without its cut (which would lose the extension).
    let base = |s: &str| -> String {
        let last = s.rsplit(['/', '\\']).next().unwrap_or_default();
        let clean: String = last.chars().filter(|c| !c.is_control()).collect();
        clean.trim().trim_start_matches('.').trim().to_string()
    };
    let name = base(raw);
    let name = if name.is_empty() && raw.trim().is_empty() {
        format!("{}.{}", sanitize_name(id), extension_for_mime(mime))
    } else {
        name
    };
    let name = name.trim_end_matches(['.', ' ']);
    let name = if name.is_empty() { "file" } else { name };
    if name.len() <= SAVE_NAME_MAX_BYTES {
        return name.to_string();
    }
    let (stem, ext) = split_extension(name);
    let ext = if ext.len() > 16 { "" } else { ext };
    let mut cut = SAVE_NAME_MAX_BYTES
        .saturating_sub(ext.len())
        .min(stem.len());
    while cut > 0 && !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    let stem = stem.get(..cut).unwrap_or_default();
    let stem = if stem.is_empty() { "file" } else { stem };
    format!("{stem}{ext}")
}

/// `photo.jpg` → (`photo`, `.jpg`); no extension → (`name`, ``).
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// Move the finished download `part` to `dir/name`, or to `name (2).ext`,
/// `name (3).ext`, … when that exists. Never overwrites: the final name is
/// first created exclusively, and only that placeholder of ours is replaced.
pub fn place_without_overwrite(part: &Path, dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    use std::io::{Error, ErrorKind};
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(Error::new(ErrorKind::InvalidInput, "unsafe file name"));
    }
    let (stem, ext) = split_extension(name);
    for n in 1..10_000u32 {
        let candidate = if n == 1 {
            name.to_string()
        } else {
            format!("{stem} ({n}){ext}")
        };
        let path = dir.join(&candidate);
        if path.parent() != Some(dir) {
            return Err(Error::new(ErrorKind::InvalidInput, "unsafe file name"));
        }
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => {
                return match std::fs::rename(part, &path) {
                    Ok(()) => Ok(path),
                    Err(e) => {
                        let _ = std::fs::remove_file(&path);
                        Err(e)
                    }
                };
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(Error::new(
        ErrorKind::AlreadyExists,
        "too many files of that name",
    ))
}

/// Remove cached originals older than `max_age`.
fn prune_media_cache(dir: &Path, max_age: Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for e in entries.flatten() {
        let old = e
            .metadata()
            .ok()
            .filter(|m| m.is_file())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > max_age);
        if old && std::fs::remove_file(e.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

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
    /// `MediaFetch.request_id` → the task waiting for the stream.
    fetches: HashMap<String, Fetch>,
    /// Bounds the fetches in flight (see [`FETCH_SLOTS`]).
    slots: Option<Arc<Semaphore>>,
    /// Originals in the cache from earlier `FetchMedia` calls.
    cached: HashMap<String, PathBuf>,
    /// `SaveMedia` jobs: the running ones and the last finished ones.
    jobs: HashMap<String, SaveJob>,
    finished_jobs: VecDeque<String>,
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
            short_id(&dev.id),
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

    /// Fetch one original to `dest` (the bytes go to a temporary name next
    /// to it first). Waits for one of the [`FETCH_SLOTS`], gives up when
    /// nothing arrives for [`FETCH_IDLE_TIMEOUT`] and stops on `cancel`.
    /// `on_bytes` hears how much has arrived.
    #[allow(clippy::too_many_arguments)]
    async fn fetch_one(
        &self,
        dev: &Arc<DeviceState>,
        request_id: &str,
        media_id: &str,
        expected_size: u64,
        dest: PathBuf,
        cancel: &CancellationToken,
        mut on_bytes: impl FnMut(u64),
    ) -> Result<PathBuf, String> {
        let slots = lock(&dev.photos)
            .slots
            .get_or_insert_with(|| Arc::new(Semaphore::new(FETCH_SLOTS)))
            .clone();
        let _permit = tokio::select! {
            p = slots.acquire_owned() => p.map_err(|_| "the daemon is shutting down".to_string())?,
            _ = cancel.cancelled() => return Err("cancelled".into()),
        };
        if !self.active(&dev.id, "photos") || !self.ctx.core.peer_has_capability(&dev.id, "streams")
        {
            return Err("the phone is not connected".into());
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        lock(&dev.photos)
            .fetches
            .insert(request_id.to_string(), Fetch { tx });
        self.ctx.core.expect_stream(
            &dev.id,
            ExpectedStream {
                ref_id: request_id.to_string(),
                index: 0,
                expected_size,
                dest,
            },
        );
        if let Err(e) = self.ctx.core.media_fetch(&dev.id, request_id, media_id) {
            self.ctx.core.forget_transfer(&dev.id, request_id);
            lock(&dev.photos).fetches.remove(request_id);
            return Err(e.to_string());
        }
        loop {
            let give_up = tokio::select! {
                ev = rx.recv() => match ev {
                    Some(FetchEvent::Progress(bytes)) => {
                        on_bytes(bytes);
                        continue;
                    }
                    Some(FetchEvent::Done(r)) => return r,
                    None => return Err("the phone disconnected".into()),
                },
                _ = tokio::time::sleep(FETCH_IDLE_TIMEOUT) => "timeout",
                _ = cancel.cancelled() => "user",
            };
            lock(&dev.photos).fetches.remove(request_id);
            self.ctx
                .core
                .cancel_transfer(&dev.id, request_id, WHOLE_TRANSFER, give_up);
            return Err(if give_up == "user" {
                "cancelled".into()
            } else {
                "the phone did not send the file (timed out)".into()
            });
        }
    }

    /// Download an original into the cache. Returns the request id;
    /// `MediaFetched` follows (after `MediaFetchFailed` when it failed).
    pub fn fetch_media(&self, dev: &Arc<DeviceState>, id: &str) -> anyhow::Result<String> {
        let row = dev
            .db()
            .media_item(id)?
            .ok_or_else(|| anyhow::anyhow!("unknown media item {id}"))?;
        let cached = lock(&dev.photos).cached.get(id).cloned().filter(|p| {
            std::fs::metadata(p)
                .is_ok_and(|m| m.is_file() && (row.size == 0 || m.len() == row.size))
        });
        if cached.is_none()
            && (!self.active(&dev.id, "photos")
                || !self.ctx.core.peer_has_capability(&dev.id, "streams"))
        {
            anyhow::bail!("device is not connected or does not support photos");
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        let features = self.clone_arc();
        let dev = dev.clone();
        let rid = request_id.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            let result = match cached {
                Some(p) => {
                    // Let the caller learn the request id first.
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    Ok(p)
                }
                None => {
                    let name = safe_file_name(&row.name, &id, &row.mime);
                    let dest = unique_path(&dev.cache_subdir("media").join(name));
                    features
                        .fetch_one(
                            &dev,
                            &rid,
                            &id,
                            row.size,
                            dest,
                            &CancellationToken::new(),
                            |_| {},
                        )
                        .await
                }
            };
            let path = match result {
                Ok(p) => {
                    lock(&dev.photos).cached.insert(id.clone(), p.clone());
                    p.to_string_lossy().into_owned()
                }
                Err(e) => {
                    warn!("media fetch {rid} failed: {e}");
                    device_signal!(
                        features,
                        &dev.id,
                        media_fetch_failed(rid.clone(), id.clone(), e)
                    );
                    String::new()
                }
            };
            device_signal!(features, &dev.id, media_fetched(rid, id, path));
        });
        Ok(request_id)
    }

    /// Inbound stream started or advanced; `true` if it is a media fetch.
    pub fn photos_on_stream_progress(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
        bytes: u64,
    ) -> bool {
        match lock(&dev.photos).fetches.get(ref_id) {
            Some(f) => {
                let _ = f.tx.send(FetchEvent::Progress(bytes));
                true
            }
            None => false,
        }
    }

    /// Inbound stream finished; `true` if it was a media fetch.
    pub async fn photos_on_stream_finished(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
        path: Option<&Path>,
        error: Option<&str>,
    ) -> bool {
        let Some(f) = lock(&dev.photos).fetches.remove(ref_id) else {
            return false;
        };
        let result = match (path, error) {
            (Some(p), None) => Ok(p.to_path_buf()),
            (_, e) => Err(e.unwrap_or("the transfer failed").to_string()),
        };
        let _ = f.tx.send(FetchEvent::Done(result));
        true
    }

    /// Peer cancelled; `true` if it was a media fetch.
    pub async fn photos_on_transfer_cancelled(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
        reason: &str,
    ) -> bool {
        let Some(f) = lock(&dev.photos).fetches.remove(ref_id) else {
            return false;
        };
        // Our expectation would otherwise wait for a stream that never comes.
        self.ctx.core.forget_transfer(&dev.id, ref_id);
        let reason = reason.strip_prefix("error:").unwrap_or(reason).trim();
        let _ = f.tx.send(FetchEvent::Done(Err(if reason.is_empty() {
            "the phone refused the item".to_string()
        } else {
            format!("the phone refused the item: {reason}")
        })));
        true
    }

    // ----- saving many items ------------------------------------------------

    /// `SaveMedia`: write the originals of `ids` into `directory`. Returns
    /// the job id; `MediaSaveProgress`, `MediaSaveItem` and
    /// `MediaSaveFinished` follow.
    pub fn save_media(
        &self,
        dev: &Arc<DeviceState>,
        ids: Vec<String>,
        directory: &str,
    ) -> anyhow::Result<String> {
        let mut seen = HashSet::new();
        let ids: Vec<String> = ids
            .into_iter()
            .filter(|i| !i.is_empty() && seen.insert(i.clone()))
            .collect();
        if ids.is_empty() {
            anyhow::bail!("no ids");
        }
        if ids.len() > SAVE_MAX_ITEMS {
            anyhow::bail!("too many items (at most {SAVE_MAX_ITEMS} per call)");
        }
        let directory = Path::new(directory.trim());
        if !directory.is_absolute() {
            anyhow::bail!("the directory must be an absolute path");
        }
        std::fs::create_dir_all(directory)
            .map_err(|e| anyhow::anyhow!("{}: {e}", directory.display()))?;
        let directory = directory
            .canonicalize()
            .map_err(|e| anyhow::anyhow!("{}: {e}", directory.display()))?;
        if !directory.is_dir() {
            anyhow::bail!("{} is not a directory", directory.display());
        }
        if !self.active(&dev.id, "photos") || !self.ctx.core.peer_has_capability(&dev.id, "streams")
        {
            anyhow::bail!("device is not connected or does not support photos");
        }
        let bytes_total = {
            let db = dev.db();
            ids.iter()
                .filter_map(|id| db.media_item(id).ok().flatten())
                .fold(0u64, |a, r| a.saturating_add(r.size))
        };
        let job_id = uuid::Uuid::new_v4().to_string();
        {
            let mut st = lock(&dev.photos);
            if st.jobs.values().filter(|j| j.state == "running").count() >= SAVE_MAX_JOBS {
                anyhow::bail!("too many saves are running; wait for one to finish");
            }
            st.jobs.insert(
                job_id.clone(),
                SaveJob::new(directory.clone(), ids.len() as u32, bytes_total),
            );
        }
        info!(
            "saving {} media items from {} to {}",
            ids.len(),
            short_id(&dev.id),
            directory.display()
        );
        let features = self.clone_arc();
        let dev = dev.clone();
        let job = job_id.clone();
        tokio::spawn(async move { features.run_save_job(&dev, &job, ids, directory).await });
        Ok(job_id)
    }

    async fn emit_save_progress(&self, dev: &Arc<DeviceState>, job: &str, p: SaveProgress) {
        device_signal!(
            self,
            &dev.id,
            media_save_progress(
                job.to_string(),
                p.done,
                p.total,
                p.failed,
                p.bytes_done,
                p.bytes_total
            )
        );
    }

    async fn run_save_job(
        self: Arc<Self>,
        dev: &Arc<DeviceState>,
        job: &str,
        ids: Vec<String>,
        directory: PathBuf,
    ) {
        let Some(cancel) = lock(&dev.photos).jobs.get(job).map(|j| j.cancel.clone()) else {
            return;
        };
        // Progress at most five times a second, however fast items finish.
        let ticker = {
            let (features, dev, job) = (self.clone(), dev.clone(), job.to_string());
            tokio::spawn(async move {
                let mut last = None;
                loop {
                    tokio::time::sleep(SAVE_PROGRESS_INTERVAL).await;
                    let Some(now) = lock(&dev.photos).jobs.get(&job).map(SaveJob::progress) else {
                        return;
                    };
                    if last.as_ref() != Some(&now) {
                        features.emit_save_progress(&dev, &job, now.clone()).await;
                        last = Some(now);
                    }
                }
            })
        };
        let tag = job.get(..8).unwrap_or(job).to_string();
        futures::stream::iter(ids.into_iter().enumerate())
            .for_each_concurrent(FETCH_SLOTS, |(index, id)| {
                let (features, cancel, directory, tag) = (&self, &cancel, &directory, &tag);
                async move {
                    if cancel.is_cancelled() {
                        return;
                    }
                    let result = features
                        .save_one(dev, job, index, &id, directory, tag, cancel)
                        .await;
                    if cancel.is_cancelled() && result.is_err() {
                        // Not a failure of the item: the job was stopped.
                        return;
                    }
                    let (path, error) = match &result {
                        Ok(p) => (p.to_string_lossy().into_owned(), String::new()),
                        Err(e) => {
                            warn!("save of media item {id} failed: {e}");
                            (String::new(), e.clone())
                        }
                    };
                    device_signal!(
                        features,
                        &dev.id,
                        media_save_item(job.to_string(), id, path, error)
                    );
                }
            })
            .await;
        ticker.abort();
        let (state, progress) = {
            let mut st = lock(&dev.photos);
            let Some(j) = st.jobs.get_mut(job) else {
                return;
            };
            j.state =
                if cancel.is_cancelled() && (j.saved.len() + j.errors.len()) < j.total as usize {
                    "cancelled"
                } else {
                    "done"
                };
            j.current.clear();
            let out = (j.state, j.progress());
            st.finished_jobs.push_back(job.to_string());
            while st.finished_jobs.len() > SAVE_KEEP_FINISHED {
                if let Some(old) = st.finished_jobs.pop_front() {
                    st.jobs.remove(&old);
                }
            }
            out
        };
        info!(
            "media save {tag} {state}: {} saved, {} failed of {}",
            progress.done, progress.failed, progress.total
        );
        let (done, failed) = (progress.done, progress.failed);
        self.emit_save_progress(dev, job, progress).await;
        device_signal!(
            self,
            &dev.id,
            media_save_finished(job.to_string(), state.to_string(), done, failed)
        );
    }

    /// Fetch one item of a save job and put it into the directory.
    #[allow(clippy::too_many_arguments)]
    async fn save_one(
        &self,
        dev: &Arc<DeviceState>,
        job: &str,
        index: usize,
        id: &str,
        directory: &Path,
        tag: &str,
        cancel: &CancellationToken,
    ) -> Result<PathBuf, String> {
        let row = dev.db().media_item(id).ok().flatten();
        let mut received = 0u64;
        let size = row.as_ref().map(|r| r.size).unwrap_or(0);
        let result = match &row {
            None => Err("unknown item (not in the index)".to_string()),
            Some(row) => {
                let name = safe_file_name(&row.name, id, &row.mime);
                if let Some(j) = lock(&dev.photos).jobs.get_mut(job) {
                    j.current = name.clone();
                }
                // Hidden while incomplete; the core adds its own temporary
                // suffix and renames to this name when all bytes are there.
                let part = directory.join(format!(".{tag}-{index}.tetheron-part"));
                let request_id = uuid::Uuid::new_v4().to_string();
                let fetched = self
                    .fetch_one(dev, &request_id, id, row.size, part, cancel, |bytes| {
                        if let Some(j) = lock(&dev.photos).jobs.get_mut(job) {
                            j.bytes_done =
                                j.bytes_done.saturating_sub(received).saturating_add(bytes);
                        }
                        received = bytes;
                    })
                    .await;
                match fetched {
                    Ok(part) => {
                        let placed = place_without_overwrite(&part, directory, &name);
                        match placed {
                            Ok(path) => {
                                if row.date_ms > 0 {
                                    // The photo keeps its date in file managers.
                                    let when =
                                        std::time::UNIX_EPOCH + Duration::from_millis(row.date_ms);
                                    if let Ok(f) = std::fs::File::options().write(true).open(&path)
                                    {
                                        let _ = f.set_modified(when);
                                    }
                                }
                                Ok(path)
                            }
                            Err(e) => {
                                let _ = std::fs::remove_file(&part);
                                Err(format!("cannot write {name}: {e}"))
                            }
                        }
                    }
                    Err(e) => Err(e),
                }
            }
        };
        if cancel.is_cancelled() && result.is_err() {
            if let Some(j) = lock(&dev.photos).jobs.get_mut(job) {
                j.bytes_done = j.bytes_done.saturating_sub(received);
            }
            return result;
        }
        if let Some(j) = lock(&dev.photos).jobs.get_mut(job) {
            j.item_finished(id, &result, received, size);
        }
        result
    }

    /// `CancelMediaSave`: stop a running job (files already written stay).
    pub fn cancel_media_save(&self, dev: &Arc<DeviceState>, job: &str) -> anyhow::Result<()> {
        match lock(&dev.photos).jobs.get(job) {
            Some(j) => {
                j.cancel.cancel();
                Ok(())
            }
            None => anyhow::bail!("unknown save job {job}"),
        }
    }

    /// `GetMediaSave`: progress or result of a job (empty when unknown).
    pub fn media_save(&self, dev: &Arc<DeviceState>, job: &str) -> Dict {
        lock(&dev.photos)
            .jobs
            .get(job)
            .map(|j| j.dict(job))
            .unwrap_or_default()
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
        // Originals fetched for viewing do not stay forever.
        let dir = dev.cache_dir.join("media");
        tokio::task::spawn_blocking(move || {
            let n = prune_media_cache(&dir, MEDIA_CACHE_MAX_AGE);
            if n > 0 {
                debug!("removed {n} old originals from {}", dir.display());
            }
        });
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
            let fetches: Vec<Fetch> = st.fetches.drain().map(|(_, f)| f).collect();
            let thumbs: Vec<(String, u32)> = st.thumbs_pending.drain().collect();
            (fetches, thumbs)
        };
        // The waiting tasks report the failure (`MediaFetched` with an empty
        // path, or the item of a save job).
        for f in fetches {
            let _ =
                f.tx.send(FetchEvent::Done(Err("the phone disconnected".into())));
        }
        for (id, _) in thumbs {
            device_signal!(self, &dev.id, thumbnail_ready(id, String::new()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_the_phone_are_made_safe() {
        assert_eq!(safe_file_name("IMG_1.jpg", "7", "image/jpeg"), "IMG_1.jpg");
        assert_eq!(safe_file_name("../../etc/passwd", "7", ""), "passwd");
        assert_eq!(safe_file_name("..", "7", "image/png"), "file");
        assert_eq!(safe_file_name("/", "7", "image/png"), "file");
        assert_eq!(safe_file_name("a\\b\\c.png", "7", ""), "c.png");
        assert_eq!(safe_file_name(".bashrc", "7", ""), "bashrc");
        assert_eq!(safe_file_name("a\nb\u{7}.jpg", "7", ""), "ab.jpg");
        assert_eq!(safe_file_name("name. ", "7", ""), "name");
        // No name: the id and an extension from the mime type.
        assert_eq!(safe_file_name("  ", "42", "image/jpeg"), "42.jpg");
        assert_eq!(safe_file_name("", "../x", "video/mp4"), "x.mp4");
    }

    #[test]
    fn long_names_are_cut_at_a_character_and_keep_the_extension() {
        let long = format!("{}.jpeg", "é".repeat(300));
        let name = safe_file_name(&long, "1", "");
        assert!(name.len() <= SAVE_NAME_MAX_BYTES);
        assert!(name.ends_with(".jpeg"));
        assert!(name.starts_with('é'));
        // A dot far from the end is no extension worth keeping.
        let odd = format!("a.{}", "b".repeat(400));
        assert!(safe_file_name(&odd, "1", "").len() <= SAVE_NAME_MAX_BYTES);
    }

    #[test]
    fn placing_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("a.jpg"), b"theirs").unwrap();
        for (n, expect) in [(1, "a (2).jpg"), (2, "a (3).jpg")] {
            let part = d.join(format!(".part{n}"));
            std::fs::write(&part, format!("ours{n}")).unwrap();
            let placed = place_without_overwrite(&part, d, "a.jpg").unwrap();
            assert_eq!(placed, d.join(expect));
            assert!(!part.exists());
            assert_eq!(
                std::fs::read(&placed).unwrap(),
                format!("ours{n}").as_bytes()
            );
        }
        assert_eq!(std::fs::read(d.join("a.jpg")).unwrap(), b"theirs");

        // Without an extension the number goes to the end.
        std::fs::write(d.join("README"), b"x").unwrap();
        let part = d.join(".p");
        std::fs::write(&part, b"y").unwrap();
        assert_eq!(
            place_without_overwrite(&part, d, "README").unwrap(),
            d.join("README (2)")
        );
    }

    #[test]
    fn placing_refuses_names_that_leave_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("inner");
        std::fs::create_dir(&inner).unwrap();
        let part = inner.join(".p");
        std::fs::write(&part, b"y").unwrap();
        for bad in ["../evil.jpg", "..", ".", "", "a/b.jpg", "/etc/x"] {
            assert!(
                place_without_overwrite(&part, &inner, bad).is_err(),
                "{bad:?} accepted"
            );
        }
        assert!(part.exists());
        assert!(!dir.path().join("evil.jpg").exists());
    }

    #[test]
    fn placing_a_missing_download_leaves_no_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert!(place_without_overwrite(&d.join(".gone"), d, "a.jpg").is_err());
        assert!(!d.join("a.jpg").exists());
    }

    #[test]
    fn job_counts_items_and_bytes() {
        let mut j = SaveJob::new(PathBuf::from("/x"), 3, 600);
        // 150 bytes of the first item arrived, then it finished.
        j.bytes_done = 150;
        j.item_finished("a", &Ok(PathBuf::from("/x/a.jpg")), 150, 200);
        assert_eq!(j.bytes_done, 200);
        // The second one failed half way: it no longer counts.
        j.bytes_done += 100;
        j.item_finished("b", &Err("the phone refused the item".into()), 100, 200);
        let p = j.progress();
        assert_eq!((p.done, p.failed, p.total), (1, 1, 3));
        assert_eq!((p.bytes_done, p.bytes_total), (200, 400));
        j.bytes_done += 200;
        j.item_finished("c", &Ok(PathBuf::from("/x/c.jpg")), 200, 200);
        let p = j.progress();
        assert_eq!((p.done, p.bytes_done, p.bytes_total), (2, 400, 400));

        let d = j.dict("job-1");
        assert_eq!(d.len(), 11);
        let saved: Vec<(String, String)> = d["saved"].try_clone().unwrap().try_into().unwrap();
        assert_eq!(saved[0], ("a".to_string(), "/x/a.jpg".to_string()));
        let errors: Vec<(String, String)> = d["errors"].try_clone().unwrap().try_into().unwrap();
        assert_eq!(
            errors,
            vec![("b".to_string(), "the phone refused the item".to_string())]
        );
    }

    #[test]
    fn old_originals_leave_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.jpg");
        let new = dir.path().join("new.jpg");
        std::fs::write(&old, b"x").unwrap();
        std::fs::write(&new, b"x").unwrap();
        let f = std::fs::File::options().write(true).open(&old).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        assert_eq!(prune_media_cache(dir.path(), Duration::from_secs(60)), 1);
        assert!(!old.exists() && new.exists());
    }
}
