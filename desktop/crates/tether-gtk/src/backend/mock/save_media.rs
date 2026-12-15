// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests of `save_media` against the mock: progress, the result, files that
//! keep their names without replacing anything, and cancel.

use std::path::Path;
use std::time::Duration;

use super::{MockBackend, PHONE_ID};
use crate::backend::{
    Backend, BackendEvent, EventReceiver, MediaKind, SaveMediaItem, SaveMediaProgress,
    SaveMediaResult,
};

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("tetheron-mock-save-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// Videos are plain placeholder files in the mock: quick to "download".
async fn videos(b: &MockBackend, n: usize) -> Vec<SaveMediaItem> {
    let page = b
        .get_media_items(PHONE_ID, MediaKind::Video, 60, 0, "")
        .await
        .unwrap();
    assert!(page.items.len() >= n);
    page.items
        .into_iter()
        .take(n)
        .map(|m| SaveMediaItem {
            id: m.id,
            name: m.name,
            date_ms: m.date_ms,
        })
        .collect()
}

async fn finish(rx: &EventReceiver, job: &str) -> (Vec<SaveMediaProgress>, SaveMediaResult) {
    let mut progress = Vec::new();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(30), rx.recv())
            .await
            .expect("the job ends")
            .unwrap();
        match ev {
            BackendEvent::SaveMediaProgress { progress: p, .. } if p.job_id == job => {
                progress.push(p);
            }
            BackendEvent::SaveMediaFinished { result, .. } if result.job_id == job => {
                return (progress, result);
            }
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saving_twice_keeps_both_copies() {
    let (tx, rx) = async_channel::unbounded();
    let b = MockBackend::new(tx);
    let dir = scratch("twice");
    let folder = dir.join("Tetheron").to_string_lossy().into_owned();
    let items = videos(&b, 4).await;

    let job = b.save_media(PHONE_ID, &items, &folder).await.unwrap();
    let (progress, result) = finish(&rx, &job).await;
    assert_eq!(progress.len(), 4);
    assert_eq!(progress.last().unwrap().saved, 4);
    assert_eq!(progress.last().unwrap().total, 4);
    assert_eq!(result.saved.len(), 4);
    assert!(result.failed.is_empty());
    assert!(!result.cancelled);
    assert_eq!(result.folder, folder);
    for item in &items {
        assert!(Path::new(&folder).join(&item.name).is_file());
    }

    // The same items again: new names, the first copies stay.
    let job = b.save_media(PHONE_ID, &items, &folder).await.unwrap();
    let (_, result) = finish(&rx, &job).await;
    assert_eq!(result.saved.len(), 4);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 8);
    let stem = items[0].name.trim_end_matches(".mp4");
    assert!(Path::new(&folder).join(format!("{stem} (2).mp4")).is_file());
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_items_fail_and_are_not_counted_as_saved() {
    let (tx, rx) = async_channel::unbounded();
    let b = MockBackend::new(tx);
    let dir = scratch("unknown");
    let folder = dir.to_string_lossy().into_owned();
    let mut items = videos(&b, 2).await;
    items.push(SaveMediaItem {
        id: "no-such-item".into(),
        name: "ghost.jpg".into(),
        date_ms: 0,
    });
    let job = b.save_media(PHONE_ID, &items, &folder).await.unwrap();
    let (progress, result) = finish(&rx, &job).await;
    assert_eq!(progress.last().unwrap().failed, 1);
    assert_eq!(result.saved.len(), 2);
    assert_eq!(result.failed.len(), 1);
    assert_eq!(result.failed[0].name, "ghost.jpg");
    assert!(!result.failed[0].reason.is_empty());
    assert!(!dir.join("ghost.jpg").exists());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_ends_the_job_early() {
    let (tx, rx) = async_channel::unbounded();
    let b = MockBackend::new(tx);
    let dir = scratch("cancel");
    let folder = dir.to_string_lossy().into_owned();
    let items = videos(&b, 12).await;
    let job = b.save_media(PHONE_ID, &items, &folder).await.unwrap();
    // The mock needs about a second per original; nothing is done yet.
    b.cancel_save_media(PHONE_ID, &job).await.unwrap();
    let (_, result) = finish(&rx, &job).await;
    assert!(result.cancelled);
    assert!(result.failed.is_empty());
    assert!(result.saved.len() < 12);
    assert_eq!(result.skipped() as usize, 12 - result.saved.len());
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        result.saved.len(),
        "no partial or temporary files stay behind"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_needs_a_known_phone_and_items() {
    let (tx, _rx) = async_channel::unbounded();
    let b = MockBackend::new(tx);
    let dir = scratch("refuse");
    let folder = dir.to_string_lossy().into_owned();
    assert!(b.save_media(PHONE_ID, &[], &folder).await.is_err());
    let items = videos(&b, 1).await;
    assert!(b.save_media("nobody", &items, &folder).await.is_err());
    std::fs::remove_dir_all(&dir).ok();
}
