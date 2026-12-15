// SPDX-License-Identifier: GPL-3.0-or-later
//! Messages: conversation sync on connect, background paging of missing
//! threads (a few requests in flight, resumable), live `MessageEvent`s,
//! desktop-local read state, sending with request ids and attachment
//! streams, and attachment fetching into the cache.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tether_core::proto::v1::StreamPurpose;
use tether_core::streams::sanitize_name;
use tether_core::{ExpectedStream, OutgoingStream, StreamSource};
use tether_i18n::gettext;
use tether_proto::v1::{self as pb};
use tracing::{debug, info, warn};

use super::{device_signal, extension_for_mime, lock, mime_for_name, DeviceState, Features};
use crate::db::MessageRow;
use crate::dbus::dicts::{conversation_dict, message_dict, Dict};
use crate::features::contacts::phones_match;

/// Concurrent `MessagesRequest`s per device.
const MAX_IN_FLIGHT: usize = 3;
/// Page size (the phone caps at 200).
const PAGE_LIMIT: u32 = 200;
/// A page request that gets no answer is dropped after this long.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// `SendMessage` without a result fails after this long (docs/reference/protocol.md).
const SEND_TIMEOUT: Duration = Duration::from_secs(60);
/// `kv` key holding the time of the last `ConversationList`.
const LAST_SYNC_KEY: &str = "messages.last_sync_ms";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JobMode {
    /// First sync of a thread: newest page, then older pages until the start.
    Full,
    /// Only messages newer than what we have.
    Catchup,
    /// Continue an interrupted first sync below `before_ms`.
    Resume,
}

#[derive(Clone, Debug)]
struct PageJob {
    thread_id: String,
    before_ms: u64,
    since_ms: u64,
    mode: JobMode,
}

#[derive(Clone, Debug)]
struct PendingSend {
    addresses: Vec<String>,
    started: Instant,
}

/// Sync bookkeeping of one device.
#[derive(Default)]
pub struct MessagesState {
    jobs: VecDeque<PageJob>,
    in_flight: HashMap<String, (PageJob, Instant)>,
    pending_sends: HashMap<String, PendingSend>,
    /// `AttachmentRequest.request_id` → `part_id`.
    pending_attachments: HashMap<String, String>,
    /// A `ConversationsRequest` is outstanding.
    pub syncing: bool,
}

/// Whether two address sets denote the same conversation.
fn same_addresses(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.iter().any(|y| phones_match(x, y)))
}

impl Features {
    /// `ConversationsRequest{since_ms}` with the newest cached date.
    pub async fn start_messages_sync(&self, dev: &Arc<DeviceState>) {
        if !self.active(&dev.id, "messages") {
            return;
        }
        if !self.ctx.config.get().device(&dev.id).sync_messages {
            return;
        }
        let since = dev.db().newest_message_date().unwrap_or(0);
        {
            let mut st = lock(&dev.messages);
            st.syncing = true;
        }
        info!(
            "requesting conversations from {} since {since}",
            &dev.id[..8]
        );
        if let Err(e) = self.ctx.core.request_conversations(&dev.id, since) {
            warn!("ConversationsRequest to {} failed: {e}", &dev.id[..8]);
            lock(&dev.messages).syncing = false;
        }
    }

    /// Store the thread list and queue page jobs for threads with gaps.
    pub async fn on_conversation_list(&self, dev: &Arc<DeviceState>, list: &pb::ConversationList) {
        let mut jobs = Vec::new();
        {
            let db = dev.db();
            for c in &list.threads {
                if c.thread_id.is_empty() {
                    continue;
                }
                if let Err(e) = db.upsert_thread(c) {
                    warn!("thread {} not stored: {e:#}", c.thread_id);
                    continue;
                }
                let (count, newest) = db.thread_stats(&c.thread_id).unwrap_or((0, 0));
                let sync = db.thread_sync(&c.thread_id).unwrap_or_default();
                if count == 0 {
                    jobs.push(PageJob {
                        thread_id: c.thread_id.clone(),
                        before_ms: 0,
                        since_ms: 0,
                        mode: JobMode::Full,
                    });
                    continue;
                }
                if c.date_ms > newest {
                    jobs.push(PageJob {
                        thread_id: c.thread_id.clone(),
                        before_ms: 0,
                        since_ms: newest,
                        mode: JobMode::Catchup,
                    });
                }
                if !sync.complete {
                    jobs.push(PageJob {
                        thread_id: c.thread_id.clone(),
                        before_ms: sync.oldest_ms,
                        since_ms: 0,
                        mode: JobMode::Resume,
                    });
                }
            }
        }
        let n = jobs.len();
        {
            let db = dev.db();
            let previous = db.kv_get(LAST_SYNC_KEY).ok().flatten().unwrap_or_default();
            if !previous.is_empty() {
                debug!(
                    "previous conversations sync of {} at {previous} ms",
                    &dev.id[..8]
                );
            }
            let _ = db.kv_set(LAST_SYNC_KEY, &tether_core::now_ms().to_string());
        }
        {
            let mut st = lock(&dev.messages);
            st.syncing = false;
            for j in jobs {
                if !st
                    .jobs
                    .iter()
                    .any(|q| q.thread_id == j.thread_id && q.mode == j.mode)
                {
                    st.jobs.push_back(j);
                }
            }
        }
        info!(
            "{} threads from {}, complete={}, {n} page jobs queued",
            list.threads.len(),
            &dev.id[..8],
            list.complete
        );
        device_signal!(self, &dev.id, conversations_changed());
        self.pump_messages(dev).await;
    }

    async fn pump_messages(&self, dev: &Arc<DeviceState>) {
        loop {
            let job = {
                let mut st = lock(&dev.messages);
                if st.in_flight.len() >= MAX_IN_FLIGHT {
                    return;
                }
                let Some(job) = st.jobs.pop_front() else {
                    return;
                };
                let request_id = uuid::Uuid::new_v4().to_string();
                st.in_flight
                    .insert(request_id.clone(), (job.clone(), Instant::now()));
                (request_id, job)
            };
            let (request_id, job) = job;
            debug!(
                "paging thread {} ({:?}, before {}, since {}) as {}",
                job.thread_id, job.mode, job.before_ms, job.since_ms, request_id
            );
            let req = pb::MessagesRequest {
                request_id: request_id.clone(),
                thread_id: job.thread_id.clone(),
                before_ms: job.before_ms,
                since_ms: job.since_ms,
                limit: PAGE_LIMIT,
            };
            if let Err(e) = self.ctx.core.request_messages(&dev.id, req) {
                warn!("MessagesRequest failed: {e}");
                let mut st = lock(&dev.messages);
                st.in_flight.remove(&request_id);
                st.jobs.clear();
                return;
            }
            let dev = dev.clone();
            tokio::spawn(async move {
                tokio::time::sleep(REQUEST_TIMEOUT).await;
                let mut st = lock(&dev.messages);
                if st.in_flight.remove(&request_id).is_some() {
                    warn!(
                        "MessagesRequest {request_id} for thread {} timed out",
                        job.thread_id
                    );
                }
            });
        }
    }

    /// Store a page and queue the next one.
    pub async fn on_messages(&self, dev: &Arc<DeviceState>, m: &pb::Messages) {
        let job = lock(&dev.messages)
            .in_flight
            .remove(&m.request_id)
            .map(|(j, _)| j);
        let mut new_rows = 0usize;
        let mut oldest = u64::MAX;
        {
            let db = dev.db();
            for msg in &m.messages {
                if msg.id.is_empty() {
                    continue;
                }
                match db.upsert_message(msg) {
                    Ok(true) => new_rows += 1,
                    Ok(false) => {}
                    Err(e) => warn!("message {} not stored: {e:#}", msg.id),
                }
                oldest = oldest.min(msg.date_ms);
            }
            if job.is_none() {
                if let Some(latest) = m.messages.iter().max_by_key(|x| x.date_ms) {
                    let _ = db.touch_thread_with_message(latest);
                }
            }
        }
        if let Some(job) = job {
            let next = {
                let db = dev.db();
                let mut sync = db.thread_sync(&job.thread_id).unwrap_or_default();
                if oldest != u64::MAX && (sync.oldest_ms == 0 || oldest < sync.oldest_ms) {
                    sync.oldest_ms = oldest;
                }
                let next = match job.mode {
                    JobMode::Catchup => m.more.then(|| PageJob {
                        before_ms: oldest,
                        ..job.clone()
                    }),
                    JobMode::Full | JobMode::Resume => {
                        if m.more && oldest != u64::MAX {
                            Some(PageJob {
                                before_ms: oldest,
                                ..job.clone()
                            })
                        } else {
                            sync.complete = true;
                            None
                        }
                    }
                };
                if let Err(e) = db.set_thread_sync(&job.thread_id, sync) {
                    warn!("thread_sync not stored: {e:#}");
                }
                next
            };
            debug!(
                "page for thread {}: {} messages ({new_rows} new), more={}",
                job.thread_id,
                m.messages.len(),
                m.more
            );
            if let Some(n) = next {
                lock(&dev.messages).jobs.push_front(n);
            }
        }
        if new_rows > 0 {
            device_signal!(self, &dev.id, conversations_changed());
        }
        self.pump_messages(dev).await;
    }

    /// Live push: store, signal, notify.
    pub async fn on_message_event(&self, dev: &Arc<DeviceState>, ev: &pb::MessageEvent) {
        let Some(msg) = &ev.message else {
            return;
        };
        if msg.id.is_empty() {
            return;
        }
        if ev.deleted {
            let existed = dev.db().delete_message(&msg.id).unwrap_or(false);
            if existed {
                device_signal!(self, &dev.id, message_removed(msg.id.clone()));
                device_signal!(self, &dev.id, conversations_changed());
            }
            return;
        }
        let (is_new, row) = {
            let db = dev.db();
            let is_new = match db.upsert_message(msg) {
                Ok(n) => n,
                Err(e) => {
                    warn!("message {} not stored: {e:#}", msg.id);
                    return;
                }
            };
            if let Err(e) = db.touch_thread_with_message(msg) {
                warn!("thread {} not updated: {e:#}", msg.thread_id);
            }
            (is_new, db.message(&msg.id).ok().flatten())
        };
        let Some(row) = row else {
            return;
        };
        let sender_name = self.sender_name(dev, &row);
        device_signal!(
            self,
            &dev.id,
            message_added(message_dict(&row, &sender_name))
        );
        device_signal!(self, &dev.id, conversations_changed());
        if is_new && row.kind == "inbox" && !row.read {
            let cfg = self.ctx.config.get();
            if cfg.message_notifications {
                if let Some(m) = &self.ctx.mirror {
                    let address = row.addresses.first().cloned().unwrap_or_default();
                    let (title, icon) = {
                        let idx = lock(&dev.contacts);
                        match idx.lookup(&address) {
                            Some(r) => (r.display_name, r.photo_path),
                            None => (address.clone(), String::new()),
                        }
                    };
                    let snippet = if row.body.trim().is_empty() && !row.attachments.is_empty() {
                        // Translators: text of the notification of a new message that has only a picture or a file.
                        gettext("Attachment")
                    } else {
                        row.body.chars().take(300).collect()
                    };
                    m.post_message(&dev.id, &row.thread_id, &title, &snippet, &icon)
                        .await;
                }
            }
        }
    }

    fn sender_name(&self, dev: &DeviceState, row: &MessageRow) -> String {
        if row.kind != "inbox" {
            return String::new();
        }
        let Some(addr) = row.addresses.first() else {
            return String::new();
        };
        lock(&dev.contacts)
            .lookup(addr)
            .map(|r| r.display_name)
            .unwrap_or_default()
    }

    /// Thread with exactly this address set, if cached.
    fn thread_for_addresses(&self, dev: &DeviceState, addresses: &[String]) -> String {
        dev.db()
            .thread_ids_and_addresses()
            .unwrap_or_default()
            .into_iter()
            .find(|(_, a)| same_addresses(a, addresses))
            .map(|(t, _)| t)
            .unwrap_or_default()
    }

    /// The SIM a message to this thread goes out on when the caller names
    /// none: the one its newest message used, as long as the phone still
    /// has it; else -1 (the phone's default SIM).
    pub fn thread_default_sim(&self, dev: &DeviceState, thread_id: &str) -> i32 {
        let remembered = dev.db().thread_sim(thread_id).ok().flatten();
        super::misc::usable_sim(remembered, &lock(&dev.misc).connectivity)
    }

    /// `SendMessage` plus one `ATTACHMENT` stream per file. Returns the request id.
    pub async fn send_message(
        &self,
        dev: &Arc<DeviceState>,
        addresses: Vec<String>,
        body: String,
        sub_id: i32,
        attachment_paths: Vec<String>,
    ) -> anyhow::Result<String> {
        let addresses: Vec<String> = addresses
            .into_iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect();
        if addresses.is_empty() {
            anyhow::bail!("no recipient");
        }
        if body.trim().is_empty() && attachment_paths.is_empty() {
            anyhow::bail!("empty message");
        }
        if !self.active(&dev.id, "messages") {
            anyhow::bail!("device is not connected or does not support messages");
        }
        let mms = !attachment_paths.is_empty() || addresses.len() > 1;
        if !attachment_paths.is_empty()
            && !self.ctx.core.peer_has_capability(&dev.id, "messages.mms")
        {
            anyhow::bail!("device does not support MMS attachments");
        }
        let mut attachments = Vec::new();
        for p in &attachment_paths {
            let meta = std::fs::metadata(p).map_err(|e| anyhow::anyhow!("{p}: {e}"))?;
            if !meta.is_file() {
                anyhow::bail!("{p}: not a regular file");
            }
            let name = Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "attachment".into());
            attachments.push(pb::OutgoingAttachment {
                mime: mime_for_name(&name).to_string(),
                name,
                size: meta.len(),
            });
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        let thread_id = self.thread_for_addresses(dev, &addresses);
        // A reply stays on the SIM of the conversation.
        let sub_id = if sub_id < 0 {
            self.thread_default_sim(dev, &thread_id)
        } else {
            sub_id
        };
        let now = tether_core::now_ms();
        let placeholder = dev
            .db()
            .insert_pending(&request_id, &thread_id, &addresses, &body, sub_id, mms, now)
            .ok();
        self.ctx.core.send_message(
            &dev.id,
            pb::SendMessage {
                request_id: request_id.clone(),
                addresses: addresses.clone(),
                body: body.clone(),
                sub_id,
                attachments: attachments.clone(),
            },
        )?;
        for (i, (p, a)) in attachment_paths.iter().zip(attachments.iter()).enumerate() {
            if let Err(e) = self.ctx.core.send_stream(
                &dev.id,
                OutgoingStream {
                    purpose: StreamPurpose::Attachment,
                    ref_id: request_id.clone(),
                    index: i as u32,
                    name: a.name.clone(),
                    mime: a.mime.clone(),
                    source: StreamSource::File(p.into()),
                },
            ) {
                warn!("attachment stream {i} for {request_id} not queued: {e}");
            }
        }
        lock(&dev.messages).pending_sends.insert(
            request_id.clone(),
            PendingSend {
                addresses,
                started: Instant::now(),
            },
        );
        info!(
            "SendMessage {request_id} to {} ({} attachments)",
            &dev.id[..8],
            attachments.len()
        );
        if let Some(id) = placeholder {
            let row = dev.db().message(&id).ok().flatten();
            if let Some(row) = row {
                device_signal!(self, &dev.id, message_added(message_dict(&row, "")));
            }
        }
        let features = self.clone_arc();
        let dev2 = dev.clone();
        let rid = request_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(SEND_TIMEOUT).await;
            let timed_out = lock(&dev2.messages)
                .pending_sends
                .get(&rid)
                .is_some_and(|p| p.started.elapsed() >= SEND_TIMEOUT);
            if timed_out {
                warn!("SendMessage {rid} timed out");
                features
                    .on_send_result(
                        &dev2,
                        &pb::SendMessageResult {
                            request_id: rid,
                            ok: false,
                            error: "timeout".into(),
                            message_id: String::new(),
                        },
                    )
                    .await;
            }
        });
        Ok(request_id)
    }

    /// `SendMessageResult` (or a local timeout / disconnect).
    pub async fn on_send_result(&self, dev: &Arc<DeviceState>, r: &pb::SendMessageResult) {
        let pending = lock(&dev.messages).pending_sends.remove(&r.request_id);
        if pending.is_none() {
            debug!("SendMessageResult for unknown request {}", r.request_id);
        }
        let failed_row = dev.db().finish_pending(&r.request_id, r.ok).ok().flatten();
        if r.ok {
            info!("message {} sent (id {})", r.request_id, r.message_id);
            device_signal!(
                self,
                &dev.id,
                message_removed(format!("pending:{}", r.request_id))
            );
        } else {
            warn!("message {} failed: {}", r.request_id, r.error);
            if let Some(row) = failed_row {
                device_signal!(self, &dev.id, message_added(message_dict(&row, "")));
            }
        }
        device_signal!(
            self,
            &dev.id,
            message_send_result(
                r.request_id.clone(),
                r.ok,
                r.error.clone(),
                r.message_id.clone()
            )
        );
        let _ = pending.map(|p| p.addresses);
    }

    /// Cached attachment path, or `""` after requesting it (`AttachmentReady` follows).
    pub async fn request_attachment(
        &self,
        dev: &Arc<DeviceState>,
        part_id: &str,
    ) -> anyhow::Result<String> {
        let att = dev
            .db()
            .attachment(part_id)?
            .ok_or_else(|| anyhow::anyhow!("unknown attachment {part_id}"))?;
        if !att.path.is_empty() && Path::new(&att.path).is_file() {
            return Ok(att.path);
        }
        if !self.active(&dev.id, "messages.mms") {
            anyhow::bail!("device is not connected or does not support MMS");
        }
        if lock(&dev.messages)
            .pending_attachments
            .values()
            .any(|p| p == part_id)
        {
            return Ok(String::new());
        }
        let ext = if att.mime.is_empty() {
            "bin"
        } else {
            extension_for_mime(&att.mime)
        };
        let dest = dev
            .cache_subdir("attachments")
            .join(format!("{}.{ext}", sanitize_name(part_id)));
        let request_id = uuid::Uuid::new_v4().to_string();
        self.ctx.core.expect_stream(
            &dev.id,
            ExpectedStream {
                ref_id: request_id.clone(),
                index: 0,
                expected_size: att.size,
                dest,
            },
        );
        self.ctx
            .core
            .request_attachment(&dev.id, &request_id, part_id)?;
        lock(&dev.messages)
            .pending_attachments
            .insert(request_id, part_id.to_string());
        Ok(String::new())
    }

    /// An inbound stream finished; `true` if it was an attachment we requested.
    pub async fn messages_on_stream_finished(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
        path: Option<&Path>,
        error: Option<&str>,
    ) -> bool {
        let Some(part_id) = lock(&dev.messages).pending_attachments.remove(ref_id) else {
            return false;
        };
        let path_str = match (path, error) {
            (Some(p), None) => {
                let s = p.to_string_lossy().into_owned();
                let stored = dev.db().set_attachment_path(&part_id, &s);
                if let Err(e) = stored {
                    warn!("attachment path not stored: {e:#}");
                }
                s
            }
            (_, err) => {
                warn!("attachment {part_id} failed: {}", err.unwrap_or("unknown"));
                String::new()
            }
        };
        device_signal!(self, &dev.id, attachment_ready(part_id, path_str));
        true
    }

    /// The peer cancelled a transfer; `true` if it was an attachment request.
    pub async fn messages_on_transfer_cancelled(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
    ) -> bool {
        let Some(part_id) = lock(&dev.messages).pending_attachments.remove(ref_id) else {
            return false;
        };
        device_signal!(self, &dev.id, attachment_ready(part_id, String::new()));
        true
    }

    /// Drop sync state and fail pending sends.
    pub async fn messages_on_disconnected(&self, dev: &Arc<DeviceState>) {
        let pending: Vec<String> = {
            let mut st = lock(&dev.messages);
            st.jobs.clear();
            st.in_flight.clear();
            st.syncing = false;
            st.pending_sends.keys().cloned().collect()
        };
        for rid in pending {
            self.on_send_result(
                dev,
                &pb::SendMessageResult {
                    request_id: rid,
                    ok: false,
                    error: "disconnected".into(),
                    message_id: String::new(),
                },
            )
            .await;
        }
        let atts: Vec<String> = lock(&dev.messages)
            .pending_attachments
            .drain()
            .map(|(_, part)| part)
            .collect();
        for part in atts {
            device_signal!(self, &dev.id, attachment_ready(part, String::new()));
        }
    }

    /// Conversation dicts, newest first.
    pub fn conversations(&self, dev: &DeviceState, limit: u32, offset: u32) -> Vec<Dict> {
        let threads = dev.db().threads(limit, offset).unwrap_or_default();
        let sims: Vec<i32> = threads
            .iter()
            .map(|t| self.thread_default_sim(dev, &t.thread_id))
            .collect();
        let idx = lock(&dev.contacts);
        threads
            .iter()
            .zip(sims)
            .map(|(t, sim)| {
                conversation_dict(
                    t,
                    &idx.names_for(&t.addresses),
                    &idx.photo_for(&t.addresses),
                    sim,
                )
            })
            .collect()
    }

    /// Message dicts of a thread, newest first.
    pub fn messages(
        &self,
        dev: &DeviceState,
        thread_id: &str,
        before_ms: u64,
        limit: u32,
    ) -> Vec<Dict> {
        let rows = dev
            .db()
            .messages(thread_id, before_ms, limit)
            .unwrap_or_default();
        rows.iter()
            .map(|r| message_dict(r, &self.sender_name(dev, r)))
            .collect()
    }

    /// One message dict (empty when unknown).
    pub fn message(&self, dev: &DeviceState, id: &str) -> Dict {
        match dev.db().message(id) {
            Ok(Some(r)) => message_dict(&r, &self.sender_name(dev, &r)),
            _ => Dict::new(),
        }
    }

    /// Body search.
    pub fn search_messages(&self, dev: &DeviceState, query: &str, limit: u32) -> Vec<Dict> {
        let rows = dev.db().search_messages(query, limit).unwrap_or_default();
        rows.iter()
            .map(|r| message_dict(r, &self.sender_name(dev, r)))
            .collect()
    }

    /// Desktop-local read state. Fails for an unknown thread.
    pub async fn mark_thread_read(
        &self,
        dev: &Arc<DeviceState>,
        thread_id: &str,
    ) -> anyhow::Result<()> {
        let changed = {
            let db = dev.db();
            if db.thread(thread_id)?.is_none() {
                anyhow::bail!("unknown thread {thread_id}");
            }
            db.mark_thread_read(thread_id).unwrap_or(0)
        };
        if changed > 0 {
            device_signal!(self, &dev.id, conversations_changed());
        }
        Ok(())
    }
}
