// SPDX-License-Identifier: GPL-3.0-or-later
//! Call log (`calllog`): catch-up since the newest cached entry on connect,
//! background paging of older entries (inclusive `before_ms`, de-duplicated
//! by id), `CallLogChanged` pushes, `GetCallLog` and the desktop-local
//! missed-call count.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tether_proto::v1::{self as pb};
use tracing::{debug, info, warn};

use super::{device_props_changed, device_signal, lock, DeviceState, Features};
use crate::dbus::dicts::{call_log_dict, Dict};

/// Page size for call log requests.
pub const PAGE_LIMIT: u32 = 200;
/// Stop background paging after this many cached entries.
pub const MAX_ENTRIES: u64 = 10_000;
/// An unanswered request is forgotten after this long.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// `kv`: the whole history has been fetched.
const COMPLETE_KEY: &str = "calllog.complete";
/// `kv`: missed calls up to this date have been seen on the desktop.
const SEEN_KEY: &str = "calls.seen_ms";

/// What a request was for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageKind {
    /// Entries newer than (or at) `since_ms`, the newest cached date.
    CatchUp { since_ms: u64 },
    /// Older history below the oldest cached entry.
    Backfill,
}

/// An outstanding request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageReq {
    pub kind: PageKind,
    pub since_ms: u64,
    pub before_ms: u64,
}

/// What to do after a page arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Ask for another page.
    Request(PageReq),
    /// Catch-up finished; continue with the backfill unless complete.
    Backfill,
    /// Nothing more; `complete` = the whole history is cached.
    Done { complete: bool },
}

/// Decide the follow-up of a page: `added` is how many ids were new,
/// `cached` the total cached afterwards. `before_ms` is inclusive on the
/// wire, so the next page starts at the oldest date of this one; a page that
/// adds nothing while stuck on the same boundary stops (many entries with one
/// timestamp would otherwise loop).
pub fn next_after_page(
    req: &PageReq,
    entries: &[pb::CallLogEntry],
    more: bool,
    added: usize,
    cached: u64,
) -> Next {
    let oldest = entries.iter().map(|e| e.date_ms).min();
    match req.kind {
        PageKind::CatchUp { since_ms } => {
            let Some(oldest) = oldest.filter(|_| more) else {
                return Next::Backfill;
            };
            let stuck = added == 0 && req.before_ms != 0 && oldest >= req.before_ms;
            if oldest <= since_ms || stuck {
                Next::Backfill
            } else {
                Next::Request(PageReq {
                    kind: req.kind,
                    since_ms,
                    before_ms: oldest,
                })
            }
        }
        PageKind::Backfill => {
            if !more {
                return Next::Done { complete: true };
            }
            let Some(oldest) = oldest else {
                return Next::Done { complete: true };
            };
            let stuck = added == 0 && req.before_ms != 0 && oldest >= req.before_ms;
            if stuck {
                return Next::Done { complete: true };
            }
            if cached >= MAX_ENTRIES {
                return Next::Done { complete: false };
            }
            Next::Request(PageReq {
                kind: PageKind::Backfill,
                since_ms: 0,
                before_ms: oldest,
            })
        }
    }
}

/// Sync bookkeeping of one device.
#[derive(Default)]
pub struct CallLogSync {
    pending: HashMap<String, (PageReq, Instant)>,
}

impl Features {
    fn send_log_request(&self, dev: &Arc<DeviceState>, req: PageReq) {
        let request_id = format!("cl-{}", uuid::Uuid::new_v4());
        {
            let mut st = lock(&dev.calls);
            st.log
                .pending
                .retain(|_, (_, t)| t.elapsed() < REQUEST_TIMEOUT);
            st.log
                .pending
                .insert(request_id.clone(), (req, Instant::now()));
        }
        debug!(
            "CallLogRequest {request_id} since={} before={} ({:?})",
            req.since_ms, req.before_ms, req.kind
        );
        if let Err(e) = self.ctx.core.request_call_log(
            &dev.id,
            pb::CallLogRequest {
                request_id: request_id.clone(),
                since_ms: req.since_ms,
                before_ms: req.before_ms,
                limit: PAGE_LIMIT,
            },
        ) {
            debug!("CallLogRequest to {}: {e}", &dev.id[..8]);
            lock(&dev.calls).log.pending.remove(&request_id);
        }
    }

    /// On connect: catch up since the newest cached entry (0 = first sync).
    pub async fn start_call_log_sync(&self, dev: &Arc<DeviceState>) {
        if !self.ctx.core.feature_active(&dev.id, "calllog") {
            return;
        }
        let (newest, _) = dev.db().call_log_bounds().unwrap_or((0, 0));
        info!("call log sync for {} since {newest}", &dev.id[..8]);
        self.send_log_request(
            dev,
            PageReq {
                kind: PageKind::CatchUp { since_ms: newest },
                since_ms: newest,
                before_ms: 0,
            },
        );
        device_props_changed!(self, &dev.id, missed_calls_changed);
    }

    fn start_backfill(&self, dev: &Arc<DeviceState>) {
        let (complete, oldest, cached) = {
            let db = dev.db();
            let complete = db.kv_get(COMPLETE_KEY).ok().flatten().as_deref() == Some("1");
            let (_, oldest) = db.call_log_bounds().unwrap_or((0, 0));
            (complete, oldest, db.call_log_len().unwrap_or(0))
        };
        if complete || cached == 0 || cached >= MAX_ENTRIES {
            return;
        }
        self.send_log_request(
            dev,
            PageReq {
                kind: PageKind::Backfill,
                since_ms: 0,
                before_ms: oldest,
            },
        );
    }

    /// `CallLog` page.
    pub async fn on_call_log(&self, dev: &Arc<DeviceState>, log: &pb::CallLog) {
        let req = lock(&dev.calls)
            .log
            .pending
            .remove(&log.request_id)
            .map(|(r, _)| r);
        let (added, cached) = {
            let db = dev.db();
            let added = match db.upsert_call_log(&log.entries) {
                Ok(n) => n,
                Err(e) => {
                    warn!("cannot store call log: {e:#}");
                    0
                }
            };
            (added, db.call_log_len().unwrap_or(0))
        };
        debug!(
            "CallLog {} from {}: {} entries, {added} new, more={}",
            log.request_id,
            &dev.id[..8],
            log.entries.len(),
            log.more
        );
        if added > 0 {
            device_signal!(self, &dev.id, call_log_changed());
            device_props_changed!(self, &dev.id, missed_calls_changed);
        }
        let Some(req) = req else {
            debug!("CallLog {} matches no request", log.request_id);
            return;
        };
        match next_after_page(&req, &log.entries, log.more, added, cached) {
            Next::Request(r) => self.send_log_request(dev, r),
            Next::Backfill => self.start_backfill(dev),
            Next::Done { complete } => {
                if complete {
                    let _ = dev.db().kv_set(COMPLETE_KEY, "1");
                    info!(
                        "call log of {} fully cached ({cached} entries)",
                        &dev.id[..8]
                    );
                }
            }
        }
    }

    /// `CallLogChanged` push.
    pub async fn on_call_log_changed(&self, dev: &Arc<DeviceState>, c: &pb::CallLogChanged) {
        let added = dev.db().upsert_call_log(&c.added).unwrap_or_else(|e| {
            warn!("cannot store call log: {e:#}");
            0
        });
        debug!(
            "CallLogChanged from {}: {} entries ({added} new)",
            &dev.id[..8],
            c.added.len()
        );
        device_signal!(self, &dev.id, call_log_changed());
        device_props_changed!(self, &dev.id, missed_calls_changed);
    }

    /// `GetCallLog(before_ms, limit)`.
    pub fn call_log(&self, dev: &DeviceState, before_ms: u64, limit: u32) -> Vec<Dict> {
        let rows = dev.db().call_log(before_ms, limit).unwrap_or_default();
        let idx = lock(&dev.contacts);
        rows.iter()
            .map(|e| {
                let hit = idx.lookup(&e.number);
                let name = hit
                    .as_ref()
                    .map(|r| r.display_name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| e.name.clone());
                let photo = hit.map(|r| r.photo_path).unwrap_or_default();
                call_log_dict(e, &name, &photo)
            })
            .collect()
    }

    /// `MissedCalls`.
    pub fn missed_calls(&self, dev: &DeviceState) -> u32 {
        let db = dev.db();
        let seen = db
            .kv_get(SEEN_KEY)
            .ok()
            .flatten()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        db.missed_calls_since(seen).unwrap_or(0)
    }

    /// `MarkCallsSeen()`.
    pub async fn mark_calls_seen(&self, dev: &Arc<DeviceState>) -> anyhow::Result<()> {
        {
            let db = dev.db();
            let (newest, _) = db.call_log_bounds()?;
            let mark = newest.max(tether_core::now_ms());
            db.kv_set(SEEN_KEY, &mark.to_string())?;
        }
        device_props_changed!(self, &dev.id, missed_calls_changed);
        Ok(())
    }

    /// Forget outstanding requests (disconnect).
    pub fn calllog_on_disconnected(&self, dev: &DeviceState) {
        lock(&dev.calls).log.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn e(id: u32, date: u64, t: pb::CallLogType) -> pb::CallLogEntry {
        pb::CallLogEntry {
            id: id.to_string(),
            number: "+15550102000".into(),
            name: "Alice".into(),
            r#type: t as i32,
            date_ms: date,
            duration_s: 10,
            sub_id: 1,
            new: t == pb::CallLogType::Missed,
        }
    }

    /// A fake phone call log: ids 1..=n, date = id * 1000, newest first,
    /// answering like the Android side (inclusive before_ms, since_ms).
    fn phone_page(n: u32, since: u64, before: u64, limit: u32) -> (Vec<pb::CallLogEntry>, bool) {
        let all: Vec<pb::CallLogEntry> = (1..=n)
            .rev()
            .map(|i| e(i, i as u64 * 1000, pb::CallLogType::Incoming))
            .filter(|x| x.date_ms >= since && (before == 0 || x.date_ms <= before))
            .collect();
        let more = all.len() > limit as usize;
        (all.into_iter().take(limit as usize).collect(), more)
    }

    /// Drive the planner against the fake phone; returns requests made.
    fn run_sync(db: &Db, n: u32, complete: bool) -> usize {
        let (newest, _) = db.call_log_bounds().unwrap();
        let mut req = Some(PageReq {
            kind: PageKind::CatchUp { since_ms: newest },
            since_ms: newest,
            before_ms: 0,
        });
        let mut requests = 0;
        let mut complete = complete;
        while let Some(r) = req.take() {
            requests += 1;
            assert!(requests < 100, "sync does not terminate");
            let (entries, more) = phone_page(n, r.since_ms, r.before_ms, PAGE_LIMIT);
            let added = db.upsert_call_log(&entries).unwrap();
            let cached = db.call_log_len().unwrap();
            req = match next_after_page(&r, &entries, more, added, cached) {
                Next::Request(r) => Some(r),
                Next::Backfill => {
                    let (_, oldest) = db.call_log_bounds().unwrap();
                    (!complete && cached > 0).then_some(PageReq {
                        kind: PageKind::Backfill,
                        since_ms: 0,
                        before_ms: oldest,
                    })
                }
                Next::Done { complete: c } => {
                    complete |= c;
                    None
                }
            };
        }
        requests
    }

    #[test]
    fn first_sync_pages_everything_with_dedupe() {
        let db = Db::open_memory().unwrap();
        run_sync(&db, 450, false);
        assert_eq!(db.call_log_len().unwrap(), 450);
        let page = db.call_log(0, 3).unwrap();
        assert_eq!(
            page.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["450", "449", "448"]
        );
        // GetCallLog pages exclusively by date.
        let next = db.call_log(448_000, 2).unwrap();
        assert_eq!(next[0].id, "447");
    }

    #[test]
    fn catch_up_only_fetches_new_entries() {
        let db = Db::open_memory().unwrap();
        run_sync(&db, 50, false);
        assert_eq!(db.call_log_len().unwrap(), 50);
        // Three new calls on the phone; history is complete already.
        let requests = run_sync(&db, 53, true);
        assert_eq!(db.call_log_len().unwrap(), 53);
        assert_eq!(requests, 1, "one catch-up page, no backfill");
    }

    #[test]
    fn stuck_boundary_terminates() {
        // 300 entries sharing one timestamp: inclusive before_ms would return
        // the same page forever.
        let same: Vec<pb::CallLogEntry> = (1..=300)
            .map(|i| e(i, 5000, pb::CallLogType::Incoming))
            .collect();
        let req = PageReq {
            kind: PageKind::Backfill,
            since_ms: 0,
            before_ms: 5000,
        };
        assert_eq!(
            next_after_page(&req, &same[..200], true, 0, 200),
            Next::Done { complete: true }
        );
        let req = PageReq {
            kind: PageKind::CatchUp { since_ms: 0 },
            since_ms: 0,
            before_ms: 5000,
        };
        assert_eq!(
            next_after_page(&req, &same[..200], true, 0, 200),
            Next::Backfill
        );
    }

    #[test]
    fn caps_history() {
        let req = PageReq {
            kind: PageKind::Backfill,
            since_ms: 0,
            before_ms: 9000,
        };
        let page = vec![e(1, 1000, pb::CallLogType::Incoming)];
        assert_eq!(
            next_after_page(&req, &page, true, 1, MAX_ENTRIES),
            Next::Done { complete: false }
        );
        assert!(matches!(
            next_after_page(&req, &page, true, 1, 10),
            Next::Request(PageReq {
                before_ms: 1000,
                ..
            })
        ));
        assert_eq!(
            next_after_page(&req, &page, false, 1, 10),
            Next::Done { complete: true }
        );
    }

    #[test]
    fn missed_count_respects_seen_mark_and_new_flag() {
        let db = Db::open_memory().unwrap();
        let mut old_seen = e(1, 1000, pb::CallLogType::Missed);
        old_seen.new = false;
        db.upsert_call_log(&[
            old_seen,
            e(2, 2000, pb::CallLogType::Missed),
            e(3, 3000, pb::CallLogType::Incoming),
            e(4, 4000, pb::CallLogType::Missed),
        ])
        .unwrap();
        assert_eq!(db.missed_calls_since(0).unwrap(), 2);
        assert_eq!(db.missed_calls_since(2000).unwrap(), 1);
        assert_eq!(db.missed_calls_since(4000).unwrap(), 0);
        // Re-upserting is idempotent and reports no new ids.
        assert_eq!(
            db.upsert_call_log(&[e(4, 4000, pb::CallLogType::Missed)])
                .unwrap(),
            0
        );
        assert_eq!(db.call_log_len().unwrap(), 4);
    }
}
