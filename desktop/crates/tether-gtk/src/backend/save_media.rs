// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving many photos and videos to a folder ("Download" in the Photos tab).
//!
//! The UI sees one small interface: [`Backend::save_media`] starts a job and
//! returns its id, [`BackendEvent::SaveMediaProgress`] and
//! [`BackendEvent::SaveMediaFinished`] report on it, and
//! [`Backend::cancel_save_media`] stops it.
//!
//! The D-Bus backend hands the job to the daemon (`SaveMedia`,
//! `MediaSaveProgress`, `MediaSaveFinished`, `GetMediaSave`), which fetches
//! and writes the files itself. [`ClientSaver`] is the same job run in this
//! process: it fetches each original through `FetchMedia`, at most
//! [`MAX_CONCURRENT`] at a time, and copies it into the folder under a name
//! that does not exist yet. The mock uses it, and the D-Bus backend falls
//! back to it when the daemon is too old to have `SaveMedia`.
//!
//! [`Backend::save_media`]: super::Backend::save_media
//! [`Backend::cancel_save_media`]: super::Backend::cancel_save_media
//! [`BackendEvent::SaveMediaProgress`]: super::BackendEvent::SaveMediaProgress
//! [`BackendEvent::SaveMediaFinished`]: super::BackendEvent::SaveMediaFinished

use std::collections::HashMap;
use std::future::Future;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use futures::channel::oneshot;
use futures::StreamExt;
use tokio::sync::watch;
use tracing::{debug, warn};

use super::{BackendError, BackendEvent, EventSender, Result};
use crate::i18n::{gettext, gettext_f};

/// Originals fetched at the same time. The transport allows four streams per
/// phone and the grid needs one for thumbnails.
pub const MAX_CONCURRENT: usize = 3;

/// How long one original may take before it counts as failed.
const FETCH_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// One item to save: the media id, the name to save it under and its date
/// (becomes the file's modification time; 0 = leave it).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SaveMediaItem {
    pub id: String,
    pub name: String,
    pub date_ms: u64,
}

/// State of a running job. `saved + failed` items are done.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SaveMediaProgress {
    pub job_id: String,
    pub total: u32,
    pub saved: u32,
    pub failed: u32,
}

impl SaveMediaProgress {
    pub fn done(&self) -> u32 {
        self.saved + self.failed
    }
}

/// A file the job wrote.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SavedMedia {
    pub id: String,
    /// Absolute path of the new file.
    pub path: String,
}

/// An item the job could not save.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FailedMedia {
    pub id: String,
    pub name: String,
    pub date_ms: u64,
    /// A sentence for the user.
    pub reason: String,
}

/// Outcome of a job. Items that were neither saved nor failed were skipped
/// because the job was cancelled.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SaveMediaResult {
    pub job_id: String,
    pub folder: String,
    pub total: u32,
    pub saved: Vec<SavedMedia>,
    pub failed: Vec<FailedMedia>,
    pub cancelled: bool,
}

impl SaveMediaResult {
    /// Items not attempted, or stopped half-way, after a cancel.
    pub fn skipped(&self) -> u32 {
        self.total
            .saturating_sub(self.saved.len() as u32)
            .saturating_sub(self.failed.len() as u32)
    }
}

// ---------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------

/// A name from the phone as a plain file name: no directories, no control
/// characters, never empty, `.` or `..`.
pub fn safe_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned();
    match cleaned.as_str() {
        "" | "." | ".." => "file".to_owned(),
        _ => cleaned,
    }
}

/// Split `name` into stem and extension (with its dot). `.tar.*` counts as
/// one extension; a leading dot is part of the stem.
fn split_extension(name: &str) -> (&str, &str) {
    let search = &name[name.char_indices().nth(1).map_or(name.len(), |(i, _)| i)..];
    let offset = name.len() - search.len();
    let Some(dot) = search.rfind('.') else {
        return (name, "");
    };
    let mut at = offset + dot;
    let stem = &name[..at];
    if let Some(tar) = stem.strip_suffix(".tar") {
        if !tar.is_empty() {
            at = tar.len();
        }
    }
    name.split_at(at)
}

/// The `n`-th candidate for `name`: the name itself, then `name (2).ext`,
/// `name (3).ext` and so on.
pub fn numbered_name(name: &str, n: u32) -> String {
    if n <= 1 {
        return name.to_owned();
    }
    let (stem, ext) = split_extension(name);
    format!("{stem} ({n}){ext}")
}

/// Create an empty file under a free name in `folder` and return its path.
/// Creating with `create_new` makes the choice safe against other programs
/// and against the other copies of this job.
fn reserve_name(folder: &Path, name: &str) -> std::io::Result<PathBuf> {
    let name = safe_file_name(name);
    let mut n = 1;
    loop {
        let path = folder.join(numbered_name(&name, n));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Why a copy did not produce a file.
#[derive(Debug)]
enum CopyError {
    Cancelled,
    /// The fetched original could not be opened.
    Source(std::io::Error),
    Io(std::io::Error),
}

impl From<std::io::Error> for CopyError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Copy `src` into `folder` as `name` without replacing anything: reserve a
/// free name, write to a temporary file next to it, then rename over the
/// reservation. Nothing is left behind on failure or cancel. Blocking.
fn copy_into_folder(
    src: &Path,
    folder: &Path,
    name: &str,
    date_ms: u64,
    cancelled: &AtomicBool,
) -> std::result::Result<PathBuf, CopyError> {
    let mut input = std::fs::File::open(src).map_err(CopyError::Source)?;
    let dest = reserve_name(folder, name)?;
    let temp = folder.join(format!(
        ".tetheron-{}-{}.part",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut write = || -> std::result::Result<(), CopyError> {
        let mut output = std::fs::File::create(&temp)?;
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err(CopyError::Cancelled);
            }
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            output.write_all(&buf[..n])?;
        }
        output.flush()?;
        if date_ms > 0 {
            // Best effort: file managers then sort the copies by the day the
            // photo was taken.
            let _ = output.set_modified(UNIX_EPOCH + Duration::from_millis(date_ms));
        }
        drop(output);
        std::fs::rename(&temp, &dest)?;
        Ok(())
    };
    match write() {
        Ok(()) => Ok(dest),
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            let _ = std::fs::remove_file(&dest);
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// The job
// ---------------------------------------------------------------------------

/// Result of fetching one original: its path in the cache, or a sentence
/// that says why it is not there.
pub type FetchResult = std::result::Result<PathBuf, String>;

enum ItemOutcome {
    Saved(SavedMedia),
    Failed(FailedMedia),
    Skipped,
}

/// Resolves when the switch turns true; never when its sender goes away.
async fn cancel_requested(cancel: &mut watch::Receiver<bool>) {
    if cancel.wait_for(|c| *c).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Run one job to its end. `fetch` resolves an item id to the cached
/// original; `progress` is called after every item that is done. At most
/// `concurrency` items are in flight. When `cancel` turns true, items not
/// yet started are skipped and items in flight are abandoned without a file.
pub async fn run_save_job<F, Fut>(
    job_id: &str,
    items: Vec<SaveMediaItem>,
    folder: &Path,
    concurrency: usize,
    cancel: watch::Receiver<bool>,
    fetch: F,
    mut progress: impl FnMut(SaveMediaProgress),
) -> SaveMediaResult
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = FetchResult>,
{
    let total = items.len() as u32;
    let mut result = SaveMediaResult {
        job_id: job_id.to_owned(),
        folder: folder.to_string_lossy().into_owned(),
        total,
        ..Default::default()
    };
    let flag = Arc::new(AtomicBool::new(*cancel.borrow()));
    let fetch = &fetch;
    let mut outcomes = futures::stream::iter(items.into_iter().map(|item| {
        let mut cancel = cancel.clone();
        let flag = flag.clone();
        async move {
            if *cancel.borrow() {
                flag.store(true, Ordering::Relaxed);
                return ItemOutcome::Skipped;
            }
            let fail = |reason: String| {
                ItemOutcome::Failed(FailedMedia {
                    id: item.id.clone(),
                    name: item.name.clone(),
                    date_ms: item.date_ms,
                    reason,
                })
            };
            let fetched = tokio::select! {
                r = fetch(item.id.clone()) => r,
                () = cancel_requested(&mut cancel) => {
                    flag.store(true, Ordering::Relaxed);
                    return ItemOutcome::Skipped;
                }
            };
            let src = match fetched {
                Ok(p) => p,
                Err(reason) => return fail(reason),
            };
            let (dir, name, date_ms) = (folder.to_owned(), item.name.clone(), item.date_ms);
            let copy_flag = flag.clone();
            let copied = tokio::task::spawn_blocking(move || {
                copy_into_folder(&src, &dir, &name, date_ms, &copy_flag)
            });
            // The copy checks the flag between chunks; keep it in step with
            // the channel while waiting.
            tokio::pin!(copied);
            let copied = loop {
                tokio::select! {
                    r = &mut copied => break r,
                    () = cancel_requested(&mut cancel), if !flag.load(Ordering::Relaxed) => {
                        flag.store(true, Ordering::Relaxed);
                    }
                }
            };
            match copied {
                Ok(Ok(path)) => ItemOutcome::Saved(SavedMedia {
                    id: item.id.clone(),
                    path: path.to_string_lossy().into_owned(),
                }),
                Ok(Err(CopyError::Cancelled)) => ItemOutcome::Skipped,
                Ok(Err(CopyError::Source(e))) => {
                    // Translators: {error} is the system's error message.
                    fail(gettext_f(
                        "The file from the phone could not be read: {error}",
                        &[("error", &e)],
                    ))
                }
                Ok(Err(CopyError::Io(e))) => {
                    // Translators: {error} is the system's error message.
                    fail(gettext_f(
                        "The file could not be written to the folder: {error}",
                        &[("error", &e)],
                    ))
                }
                Err(e) => fail(e.to_string()),
            }
        }
    }))
    .buffer_unordered(concurrency.max(1));

    while let Some(outcome) = outcomes.next().await {
        match outcome {
            ItemOutcome::Saved(s) => result.saved.push(s),
            ItemOutcome::Failed(f) => result.failed.push(f),
            ItemOutcome::Skipped => continue,
        }
        progress(SaveMediaProgress {
            job_id: job_id.to_owned(),
            total,
            saved: result.saved.len() as u32,
            failed: result.failed.len() as u32,
        });
    }
    result.cancelled = flag.load(Ordering::Relaxed) || *cancel.borrow();
    // A cancel that arrived after the last item changed nothing.
    if result.skipped() == 0 {
        result.cancelled = false;
    }
    result
}

// ---------------------------------------------------------------------------
// Client-side saver (per backend)
// ---------------------------------------------------------------------------

/// Starts `FetchMedia` for one id and returns the request id.
pub type FetchStarter =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<String>> + Send>> + Send + Sync>;

/// What a waiter gets: the path, or the reason there is none.
type Fetched = std::result::Result<String, String>;
type Waiters = HashMap<(String, String), Vec<oneshot::Sender<Fetched>>>;

#[derive(Default)]
struct SaverInner {
    /// (device id, media id) → who waits for its `MediaFetched`.
    waiters: Mutex<Waiters>,
    /// (device id, media id) → reason from `MediaFetchFailed`, until the
    /// `MediaFetched` with the empty path arrives.
    reasons: Mutex<HashMap<(String, String), String>>,
    /// Job id → cancel switch.
    jobs: Mutex<HashMap<String, watch::Sender<bool>>>,
    next_job: AtomicU64,
}

/// Runs save jobs in this process on top of `FetchMedia` / `MediaFetched`.
/// A backend creates one with [`ClientSaver::new`] and calls
/// [`ClientSaver::observe`] where it sends its events, so the saver sees
/// `MediaFetched`. Events are not delayed or reordered by this.
#[derive(Clone)]
pub struct ClientSaver {
    inner: Arc<SaverInner>,
    tx: EventSender,
}

impl ClientSaver {
    /// A saver that reports its jobs to `ui`. The backend must show it every
    /// event it sends ([`ClientSaver::observe`]) before sending it.
    pub fn new(ui: EventSender) -> Self {
        Self {
            inner: Arc::default(),
            tx: ui,
        }
    }

    /// Hand a `MediaFetched` event (and the reason from a `MediaFetchFailed`
    /// before it) to the jobs that wait for it. Cheap for every other event.
    pub fn observe(&self, ev: &BackendEvent) {
        match ev {
            BackendEvent::MediaFetchFailed {
                device_id,
                id,
                error,
                ..
            } => {
                let key = (device_id.clone(), id.clone());
                if self
                    .inner
                    .waiters
                    .lock()
                    .expect("waiters lock")
                    .contains_key(&key)
                {
                    self.inner
                        .reasons
                        .lock()
                        .expect("reasons lock")
                        .insert(key, error.clone());
                }
            }
            BackendEvent::MediaFetched {
                device_id,
                id,
                path,
                ..
            } => {
                let key = (device_id.clone(), id.clone());
                let reason = self
                    .inner
                    .reasons
                    .lock()
                    .expect("reasons lock")
                    .remove(&key);
                let waiting = self
                    .inner
                    .waiters
                    .lock()
                    .expect("waiters lock")
                    .remove(&key)
                    .unwrap_or_default();
                let fetched: Fetched = if path.is_empty() {
                    Err(reason.unwrap_or_default())
                } else {
                    Ok(path.clone())
                };
                for tx in waiting {
                    let _ = tx.send(fetched.clone());
                }
            }
            _ => {}
        }
    }

    /// Whether `job_id` is a job of this saver that still runs.
    pub fn has_job(&self, job_id: &str) -> bool {
        self.inner
            .jobs
            .lock()
            .expect("jobs lock")
            .contains_key(job_id)
    }

    /// Fetch one original and wait for its path.
    async fn fetch_original(
        &self,
        device_id: &str,
        id: String,
        start: &FetchStarter,
    ) -> FetchResult {
        let key = (device_id.to_owned(), id.clone());
        let (tx, rx) = oneshot::channel();
        // Register first: the event may arrive before `FetchMedia` returns.
        self.inner
            .waiters
            .lock()
            .expect("waiters lock")
            .entry(key.clone())
            .or_default()
            .push(tx);
        let forget = || {
            let mut waiters = self.inner.waiters.lock().expect("waiters lock");
            if let Some(list) = waiters.get_mut(&key) {
                list.retain(|tx| !tx.is_canceled());
                if list.is_empty() {
                    waiters.remove(&key);
                }
            }
        };
        if let Err(e) = start(id).await {
            drop(rx);
            forget();
            return Err(e.to_string());
        }
        match tokio::time::timeout(FETCH_TIMEOUT, rx).await {
            Ok(Ok(Ok(path))) => Ok(PathBuf::from(path)),
            Ok(Ok(Err(reason))) if !reason.is_empty() => Err(reason),
            Ok(_) => Err(gettext("The phone did not send this file.")),
            Err(_) => {
                forget();
                Err(gettext("The phone took too long to send this file."))
            }
        }
    }

    /// Start a job and return its id. Fails when the folder cannot be
    /// created or there is nothing to save.
    pub fn start(
        &self,
        device_id: &str,
        items: &[SaveMediaItem],
        folder: &str,
        fetch: FetchStarter,
    ) -> Result<String> {
        if items.is_empty() {
            return Err(BackendError::Daemon(gettext("Nothing was selected.")));
        }
        if folder.is_empty() {
            return Err(BackendError::Daemon(gettext("No folder was chosen.")));
        }
        let folder = PathBuf::from(folder);
        std::fs::create_dir_all(&folder).map_err(|e| {
            // Translators: {folder} is a path, {error} the system's error
            // message.
            BackendError::Daemon(gettext_f(
                "The folder {folder} cannot be used: {error}",
                &[("folder", &folder.display()), ("error", &e)],
            ))
        })?;
        let job_id = format!(
            "client-save-{}",
            self.inner.next_job.fetch_add(1, Ordering::Relaxed) + 1
        );
        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.inner
            .jobs
            .lock()
            .expect("jobs lock")
            .insert(job_id.clone(), cancel_tx);

        let saver = self.clone();
        let device_id = device_id.to_owned();
        let items = items.to_vec();
        let id = job_id.clone();
        tokio::spawn(async move {
            debug!(job = %id, items = items.len(), "save job started");
            let (progress_tx, progress_rx) = async_channel::unbounded::<SaveMediaProgress>();
            let ui = saver.tx.clone();
            let dev = device_id.clone();
            let forward = tokio::spawn(async move {
                while let Ok(progress) = progress_rx.recv().await {
                    let _ = ui
                        .send(BackendEvent::SaveMediaProgress {
                            device_id: dev.clone(),
                            progress,
                        })
                        .await;
                }
            });
            let result = run_save_job(
                &id,
                items,
                &folder,
                MAX_CONCURRENT,
                cancel_rx,
                |media_id| saver.fetch_original(&device_id, media_id, &fetch),
                |p| {
                    let _ = progress_tx.try_send(p);
                },
            )
            .await;
            drop(progress_tx);
            // Progress first, then the result.
            let _ = forward.await;
            saver.inner.jobs.lock().expect("jobs lock").remove(&id);
            if !result.failed.is_empty() {
                warn!(job = %id, failed = result.failed.len(), "save job finished with failures");
            }
            let _ = saver
                .tx
                .send(BackendEvent::SaveMediaFinished { device_id, result })
                .await;
        });
        Ok(job_id)
    }

    /// Stop a job. Unknown ids (already finished) are not an error.
    pub fn cancel(&self, job_id: &str) {
        if let Some(tx) = self.inner.jobs.lock().expect("jobs lock").get(job_id) {
            let _ = tx.send(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tetheron-save-test-{}-{tag}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn item(id: &str, name: &str) -> SaveMediaItem {
        SaveMediaItem {
            id: id.into(),
            name: name.into(),
            date_ms: 0,
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn numbered_names_keep_the_extension() {
        assert_eq!(numbered_name("IMG_1.jpg", 1), "IMG_1.jpg");
        assert_eq!(numbered_name("IMG_1.jpg", 2), "IMG_1 (2).jpg");
        assert_eq!(numbered_name("IMG_1.jpg", 11), "IMG_1 (11).jpg");
        assert_eq!(numbered_name("notes", 2), "notes (2)");
        assert_eq!(numbered_name(".hidden", 2), ".hidden (2)");
        assert_eq!(numbered_name(".hidden.png", 2), ".hidden (2).png");
        assert_eq!(numbered_name("backup.tar.gz", 3), "backup (3).tar.gz");
        assert_eq!(numbered_name(".tar.gz", 2), ".tar (2).gz");
        assert_eq!(numbered_name("a.b.c.mp4", 2), "a.b.c (2).mp4");
        assert_eq!(numbered_name("ünï.jpg", 2), "ünï (2).jpg");
        assert_eq!(numbered_name("é", 2), "é (2)");
    }

    #[test]
    fn names_from_the_phone_cannot_leave_the_folder() {
        assert_eq!(safe_file_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_file_name("DCIM/Camera/IMG.jpg"), "IMG.jpg");
        assert_eq!(safe_file_name("a\\b.jpg"), "b.jpg");
        assert_eq!(safe_file_name(".."), "file");
        assert_eq!(safe_file_name("."), "file");
        assert_eq!(safe_file_name(""), "file");
        assert_eq!(safe_file_name("dir/"), "file");
        assert_eq!(safe_file_name("a\0b\n.jpg"), "ab.jpg");
    }

    #[test]
    fn copy_never_replaces_a_file() {
        let dir = scratch("copy");
        let src = dir.join("src.bin");
        std::fs::write(&src, b"new").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("photo.jpg"), b"old").unwrap();
        let flag = AtomicBool::new(false);
        let a = copy_into_folder(&src, &out, "photo.jpg", 1_700_000_000_000, &flag).unwrap();
        let b = copy_into_folder(&src, &out, "photo.jpg", 0, &flag).unwrap();
        assert_eq!(a, out.join("photo (2).jpg"));
        assert_eq!(b, out.join("photo (3).jpg"));
        assert_eq!(std::fs::read(out.join("photo.jpg")).unwrap(), b"old");
        assert_eq!(std::fs::read(&a).unwrap(), b"new");
        let mtime = std::fs::metadata(&a).unwrap().modified().unwrap();
        assert_eq!(
            mtime.duration_since(UNIX_EPOCH).unwrap().as_secs(),
            1_700_000_000
        );
        assert_eq!(names(&out), ["photo (2).jpg", "photo (3).jpg", "photo.jpg"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn failed_and_cancelled_copies_leave_nothing() {
        let dir = scratch("clean");
        let flag = AtomicBool::new(false);
        let missing = copy_into_folder(&dir.join("nope"), &dir, "x.jpg", 0, &flag);
        assert!(matches!(missing, Err(CopyError::Source(_))));
        let src = dir.join("src.bin");
        std::fs::write(&src, b"data").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        flag.store(true, Ordering::Relaxed);
        let cancelled = copy_into_folder(&src, &out, "x.jpg", 0, &flag);
        assert!(matches!(cancelled, Err(CopyError::Cancelled)));
        assert!(names(&out).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn job_counts_saved_and_failed_and_numbers_duplicates() {
        let dir = scratch("job");
        let src = dir.join("original.bin");
        std::fs::write(&src, b"pixels").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let items = vec![
            item("1", "IMG.jpg"),
            item("2", "IMG.jpg"),
            item("bad", "broken.jpg"),
            item("3", "IMG.jpg"),
            item("gone", "gone.mp4"),
        ];
        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let mut seen = Vec::new();
        let result = run_save_job(
            "job-1",
            items,
            &out,
            3,
            cancel_rx,
            |id| {
                let src = src.clone();
                async move {
                    match id.as_str() {
                        "bad" => Err("The phone did not send this file.".to_owned()),
                        "gone" => Ok(PathBuf::from("/nonexistent/tetheron/file")),
                        _ => Ok(src),
                    }
                }
            },
            |p| seen.push(p),
        )
        .await;
        assert_eq!(result.total, 5);
        assert_eq!(result.saved.len(), 3);
        assert_eq!(result.failed.len(), 2);
        assert!(!result.cancelled);
        assert_eq!(result.skipped(), 0);
        let mut failed: Vec<&str> = result.failed.iter().map(|f| f.id.as_str()).collect();
        failed.sort();
        assert_eq!(failed, ["bad", "gone"]);
        assert!(result.failed.iter().all(|f| !f.reason.is_empty()));
        assert_eq!(names(&out), ["IMG (2).jpg", "IMG (3).jpg", "IMG.jpg"]);
        // One progress report per finished item, counting up.
        assert_eq!(seen.len(), 5);
        assert_eq!(seen.last().unwrap().done(), 5);
        assert_eq!(seen.last().unwrap().saved, 3);
        assert_eq!(seen.last().unwrap().failed, 2);
        assert!(seen.windows(2).all(|w| w[0].done() + 1 == w[1].done()));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn job_never_runs_more_than_the_limit_at_once() {
        let dir = scratch("limit");
        let src = dir.join("original.bin");
        std::fs::write(&src, b"x").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let items: Vec<_> = (0..12)
            .map(|i| item(&i.to_string(), &format!("{i}.jpg")))
            .collect();
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let result = run_save_job(
            "job-2",
            items,
            &out,
            MAX_CONCURRENT,
            cancel_rx,
            |_| {
                let (running, peak, src) = (running.clone(), peak.clone(), src.clone());
                async move {
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    running.fetch_sub(1, Ordering::SeqCst);
                    Ok(src)
                }
            },
            |_| {},
        )
        .await;
        assert_eq!(result.saved.len(), 12);
        assert_eq!(peak.load(Ordering::SeqCst), MAX_CONCURRENT);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancel_skips_the_rest_and_reports_only_real_files() {
        let dir = scratch("cancel");
        let src = dir.join("original.bin");
        std::fs::write(&src, b"x").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let items: Vec<_> = (0..10)
            .map(|i| item(&i.to_string(), &format!("{i}.jpg")))
            .collect();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let cancel_tx = Arc::new(cancel_tx);
        let started = Arc::new(AtomicUsize::new(0));
        let result = run_save_job(
            "job-3",
            items,
            &out,
            3,
            cancel_rx,
            |id| {
                let (src, started) = (src.clone(), started.clone());
                async move {
                    started.fetch_add(1, Ordering::SeqCst);
                    if id == "0" || id == "1" {
                        return Ok(src);
                    }
                    // The rest never arrive: only a cancel ends them.
                    std::future::pending::<FetchResult>().await
                }
            },
            {
                let cancel_tx = cancel_tx.clone();
                move |p: SaveMediaProgress| {
                    if p.done() == 2 {
                        let _ = cancel_tx.send(true);
                    }
                }
            },
        )
        .await;
        assert!(result.cancelled);
        assert_eq!(result.saved.len(), 2);
        assert!(result.failed.is_empty());
        assert_eq!(result.skipped(), 8);
        // Items after the cancel were never asked for.
        assert!(started.load(Ordering::SeqCst) <= 5);
        assert_eq!(names(&out), ["0.jpg", "1.jpg"]);
        for s in &result.saved {
            assert!(Path::new(&s.path).is_file());
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancel_after_the_last_item_is_not_a_cancelled_job() {
        let dir = scratch("late");
        let src = dir.join("original.bin");
        std::fs::write(&src, b"x").unwrap();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let result = run_save_job(
            "job-4",
            vec![item("1", "a.jpg")],
            &dir.join("."),
            3,
            cancel_rx,
            |_| {
                let src = src.clone();
                async move { Ok(src) }
            },
            move |_| {
                let _ = cancel_tx.send(true);
            },
        )
        .await;
        assert!(!result.cancelled);
        assert_eq!(result.saved.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The saver end to end with a fake `FetchMedia`: events through the tap,
    /// progress before the result, failures counted, nothing overwritten.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn client_saver_follows_media_fetched_events() {
        let dir = scratch("saver");
        let src = dir.join("original.bin");
        std::fs::write(&src, b"pixels").unwrap();
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("a.jpg"), b"mine").unwrap();

        let (ui_tx, ui_rx) = async_channel::unbounded::<BackendEvent>();
        let saver = ClientSaver::new(ui_tx.clone());
        let (backend_tx, observer) = (ui_tx, saver.clone());
        let src_path = src.to_string_lossy().into_owned();
        let fetch: FetchStarter = Arc::new(move |id: String| {
            let tx = backend_tx.clone();
            let observer = observer.clone();
            let path = src_path.clone();
            Box::pin(async move {
                if id == "refused" {
                    return Err(BackendError::Daemon("not connected".into()));
                }
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    if id == "empty" {
                        let failed = BackendEvent::MediaFetchFailed {
                            device_id: "phone".into(),
                            request_id: format!("r-{id}"),
                            id: id.clone(),
                            error: "the phone disconnected".into(),
                        };
                        observer.observe(&failed);
                        let _ = tx.send(failed).await;
                    }
                    let ev = BackendEvent::MediaFetched {
                        device_id: "phone".into(),
                        request_id: format!("r-{id}"),
                        path: if id == "empty" { String::new() } else { path },
                        id,
                    };
                    observer.observe(&ev);
                    let _ = tx.send(ev).await;
                });
                Ok("request".to_owned())
            })
        });
        let items = [
            item("1", "a.jpg"),
            item("empty", "b.jpg"),
            item("refused", "c.jpg"),
            item("2", "d.jpg"),
        ];
        let job = saver
            .start("phone", &items, &out.to_string_lossy(), fetch)
            .unwrap();

        let mut progress = Vec::new();
        let result = loop {
            let ev = tokio::time::timeout(Duration::from_secs(10), ui_rx.recv())
                .await
                .expect("job finishes")
                .unwrap();
            match ev {
                BackendEvent::SaveMediaProgress { progress: p, .. } => progress.push(p),
                BackendEvent::SaveMediaFinished { device_id, result } => {
                    assert_eq!(device_id, "phone");
                    break result;
                }
                // The backend's own events reach the UI as before.
                BackendEvent::MediaFetched { .. } | BackendEvent::MediaFetchFailed { .. } => {}
                other => panic!("unexpected event {other}"),
            }
        };
        assert_eq!(result.job_id, job);
        assert_eq!(progress.len(), 4);
        assert_eq!(result.saved.len(), 2);
        assert_eq!(result.failed.len(), 2);
        // The daemon's reason for a failed fetch is passed on.
        let empty = result.failed.iter().find(|f| f.id == "empty").unwrap();
        assert_eq!(empty.reason, "the phone disconnected");
        assert!(saver.inner.reasons.lock().unwrap().is_empty());
        assert!(!result.cancelled);
        assert_eq!(names(&out), ["a (2).jpg", "a.jpg", "d.jpg"]);
        assert_eq!(std::fs::read(out.join("a.jpg")).unwrap(), b"mine");
        assert!(saver.inner.waiters.lock().unwrap().is_empty());
        assert!(saver.inner.jobs.lock().unwrap().is_empty());
        // Cancelling a finished job is harmless.
        saver.cancel(&job);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn client_saver_refuses_an_empty_job_and_a_bad_folder() {
        let (ui_tx, _ui_rx) = async_channel::unbounded::<BackendEvent>();
        let saver = ClientSaver::new(ui_tx);
        let fetch: FetchStarter = Arc::new(|_| Box::pin(async { Ok(String::new()) }));
        assert!(saver.start("phone", &[], "/tmp", fetch.clone()).is_err());
        assert!(saver
            .start("phone", &[item("1", "a")], "", fetch.clone())
            .is_err());
        assert!(saver
            .start("phone", &[item("1", "a")], "/proc/tetheron/nope", fetch)
            .is_err());
    }
}
