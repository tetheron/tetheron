// SPDX-License-Identifier: GPL-3.0-or-later
//! File transfer in both directions: `FileOffer`/`FileAccept`, auto-accept,
//! `FILE` streams into the download directory, progress and history.

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tether_core::proto::v1::StreamPurpose;
use tether_core::streams::{sanitize_name, unique_path, WHOLE_TRANSFER};
use tether_core::{ExpectedStream, OutgoingStream, StreamDirection, StreamSource};
use tether_i18n::{gettext, gettext_f, ngettext_f};
use tether_proto::v1::{self as pb};
use tracing::{debug, info, warn};

use super::{device_signal, lock, mime_for_name, DeviceState, Features};
use crate::db::Db;
use crate::dbus::dicts::{transfer_dict, Dict};

/// An unanswered offer is cancelled after this long (docs/reference/protocol.md "Files").
const OFFER_TIMEOUT: Duration = Duration::from_secs(60);
/// Transfers remembered per device.
const HISTORY: usize = 20;

/// One file of a transfer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TransferFile {
    /// Display name (sanitised for incoming files).
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// Mime type.
    pub mime: String,
    /// Bytes moved so far.
    pub bytes_done: u64,
    /// Final path (incoming: where it landed; outgoing: the source).
    pub path: String,
    /// `pending|running|done|failed|cancelled`.
    pub state: String,
}

/// A transfer (D-Bus "transfer dict").
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Transfer {
    /// Random id chosen by the sender.
    pub transfer_id: String,
    /// `in` / `out`.
    pub direction: String,
    /// Files in offer order.
    pub files: Vec<TransferFile>,
    /// `offered|accepted|running|done|failed|cancelled|rejected`.
    pub state: String,
    /// Failure reason.
    pub error: String,
    /// When the offer was made/received.
    pub started_ms: u64,
}

impl Transfer {
    /// Sum of bytes moved.
    pub fn bytes_done(&self) -> u64 {
        self.files.iter().map(|f| f.bytes_done).sum()
    }
    /// Sum of sizes.
    pub fn bytes_total(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
    fn is_terminal(&self) -> bool {
        matches!(
            self.state.as_str(),
            "done" | "failed" | "cancelled" | "rejected"
        )
    }
    fn settle(&mut self) {
        if self.is_terminal() {
            return;
        }
        if self.files.iter().all(|f| f.state == "done") {
            self.state = "done".into();
        } else if self
            .files
            .iter()
            .all(|f| matches!(f.state.as_str(), "done" | "failed" | "cancelled"))
        {
            self.state = if self.files.iter().any(|f| f.state == "cancelled") {
                "cancelled".into()
            } else {
                "failed".into()
            };
        }
    }
}

/// Why `SendFilesWithNotification` sent nothing, as the text of the
/// notification.
#[derive(Debug)]
struct NotSent {
    summary: String,
    body: String,
}

impl std::fmt::Display for NotSent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.summary, self.body)
    }
}

impl std::error::Error for NotSent {}

fn not_sent_summary(device: &str) -> String {
    // Translators: {device} is the name of a phone; title of a notification.
    gettext_f("Could not send to {device}", &[("device", &device)])
}

/// Transfers of one device (active first, then history).
#[derive(Default)]
pub struct FilesState {
    transfers: VecDeque<Transfer>,
    /// Outgoing transfers whose end is shown as a desktop notification
    /// (`SendFilesWithNotification`).
    announce: HashSet<String>,
}

impl FilesState {
    /// Load the recent history from the database.
    pub fn load(db: &Db) -> Self {
        let transfers = db
            .recent_transfers(HISTORY as u32)
            .unwrap_or_default()
            .iter()
            .filter_map(|j| serde_json::from_str::<Transfer>(j).ok())
            .map(|mut t| {
                if !t.is_terminal() {
                    t.state = "failed".into();
                    t.error = "daemon restarted".into();
                }
                t
            })
            .collect();
        Self {
            transfers,
            announce: HashSet::new(),
        }
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Transfer> {
        self.transfers.iter_mut().find(|t| t.transfer_id == id)
    }

    fn push(&mut self, t: Transfer) {
        self.transfers.retain(|x| x.transfer_id != t.transfer_id);
        self.transfers.push_front(t);
        while self.transfers.len() > HISTORY {
            // Drop the oldest finished transfer; never an active one.
            if let Some(pos) = self.transfers.iter().rposition(|t| t.is_terminal()) {
                self.transfers.remove(pos);
            } else {
                break;
            }
        }
    }

    /// All transfers, newest first.
    pub fn all(&self) -> Vec<Transfer> {
        self.transfers.iter().cloned().collect()
    }
}

impl Features {
    fn persist_transfer(&self, dev: &DeviceState, t: &Transfer) {
        if let Ok(json) = serde_json::to_string(t) {
            if let Err(e) = dev
                .db()
                .upsert_transfer(&t.transfer_id, t.started_ms, &json)
            {
                warn!("transfer {} not stored: {e:#}", t.transfer_id);
            }
        }
    }

    async fn publish_transfer(&self, dev: &Arc<DeviceState>, id: &str) {
        let t = lock(&dev.files)
            .transfers
            .iter()
            .find(|t| t.transfer_id == id)
            .cloned();
        if let Some(t) = t {
            if t.is_terminal() {
                self.persist_transfer(dev, &t);
            }
            device_signal!(self, &dev.id, transfer_updated(transfer_dict(&t)));
            if t.is_terminal() && lock(&dev.files).announce.remove(id) {
                self.announce_sent(&dev.id, &t).await;
            }
        }
    }

    /// Name of a phone for a notification.
    fn phone_name(&self, id: &str) -> String {
        self.ctx
            .core
            .device(id)
            .map(|d| d.name)
            .filter(|n| !n.trim().is_empty())
            // Translators: stands in for the name of a phone when it is not known, as in "File received from phone".
            .unwrap_or_else(|| gettext("phone"))
    }

    /// The notification at the end of a transfer that was started without a
    /// window (`SendFilesWithNotification`).
    async fn announce_sent(&self, device_id: &str, t: &Transfer) {
        let Some(m) = &self.ctx.mirror else {
            return;
        };
        let device = self.phone_name(device_id);
        let files = match t.files.as_slice() {
            [one] => one.name.clone(),
            many => {
                let n = many.len() as u64;
                // Translators: body of a notification about files sent to a phone. {n} is 2 or more.
                ngettext_f("{n} file", "{n} files", n, &[("n", &n)])
            }
        };
        match t.state.as_str() {
            "done" => {
                // Translators: {device} is the name of a phone; title of a notification. The body names the file or says how many files.
                let summary = gettext_f("Sent to {device}", &[("device", &device)]);
                m.simple_text("document-send", &summary, &files).await;
            }
            // Cancelled in the app or with tether-cli: the user knows.
            "cancelled" if t.error == "user" => {}
            state => {
                let reason = match (state, t.error.as_str()) {
                    // Translators: body of a notification; the phone did not accept the files that were sent to it.
                    ("rejected", _) => gettext("The phone declined."),
                    // Translators: body of a notification; files were offered to the phone and nobody accepted them there in time.
                    (_, "timeout") => gettext("The phone did not answer."),
                    // Translators: body of a notification; a file transfer stopped half-way.
                    (_, "disconnected") => gettext("The connection was lost."),
                    // Translators: body of a notification; a file transfer was stopped on the phone.
                    ("cancelled", _) => gettext("Cancelled on the phone."),
                    (_, other) => other.to_string(),
                };
                let summary = not_sent_summary(&device);
                m.simple_text("dialog-error", &summary, &format!("{files}\n{reason}"))
                    .await;
            }
        }
    }

    /// `SendFilesWithNotification`: [`Features::send_files`] for a caller
    /// that has no window, such as an entry of the file manager's menu. What
    /// goes wrong is said in a desktop notification as well as in the error,
    /// and so is the end of the transfer. Folders are left out.
    pub async fn send_files_with_notification(
        &self,
        device_id: &str,
        paths: Vec<String>,
    ) -> anyhow::Result<String> {
        let result = self.send_files_announced(device_id, paths).await;
        if let (Err(e), Some(m)) = (&result, &self.ctx.mirror) {
            let (summary, body) = match e.downcast_ref::<NotSent>() {
                Some(NotSent { summary, body }) => (summary.clone(), body.clone()),
                None => (
                    not_sent_summary(&self.phone_name(device_id)),
                    format!("{e:#}"),
                ),
            };
            m.simple_text("dialog-error", &summary, &body).await;
        }
        result
    }

    async fn send_files_announced(
        &self,
        device_id: &str,
        paths: Vec<String>,
    ) -> anyhow::Result<String> {
        let paired = tether_core::pairing::is_device_id(device_id)
            && self.ctx.core.device(device_id).is_some_and(|d| d.paired);
        if !paired {
            return Err(NotSent {
                // Translators: title of a notification; "Send to <phone>" was chosen in the file manager.
                summary: gettext("Files not sent"),
                // Translators: body of a notification; the phone was unpaired after its entry was added to the file manager's menu.
                body: gettext("That phone is not paired with this computer any more."),
            }
            .into());
        }
        let device = self.phone_name(device_id);
        if !self.active(device_id, "files")
            || !self.ctx.core.peer_has_capability(device_id, "streams")
        {
            return Err(NotSent {
                // Translators: {device} is the name of a phone; title of a notification.
                summary: gettext_f("{device} is not connected", &[("device", &device)]),
                // Translators: body of a notification; files could not be sent because the phone is not connected.
                body: gettext("Nothing was sent. Connect the phone and send the files again."),
            }
            .into());
        }
        // The phone takes files only (docs/reference/protocol.md "Files").
        let files: Vec<String> = paths
            .into_iter()
            .filter(|p| !Path::new(p).is_dir())
            .collect();
        if files.is_empty() {
            return Err(NotSent {
                summary: not_sent_summary(&device),
                // Translators: body of a notification; "Send to <phone>" was chosen in the file manager for folders, or for files that are on another computer.
                body: gettext("Select files that are on this computer. Folders cannot be sent."),
            }
            .into());
        }
        let dev = self.device(device_id)?;
        let id = self.send_files(&dev, files).await?;
        // The phone can have answered already.
        let ended = {
            let mut st = lock(&dev.files);
            let ended = st
                .transfers
                .iter()
                .find(|t| t.transfer_id == id && t.is_terminal())
                .cloned();
            if ended.is_none() {
                st.announce.insert(id.clone());
            }
            ended
        };
        if let Some(t) = ended {
            self.announce_sent(device_id, &t).await;
        }
        Ok(id)
    }

    /// Offer files to the phone. Returns the transfer id.
    pub async fn send_files(
        &self,
        dev: &Arc<DeviceState>,
        paths: Vec<String>,
    ) -> anyhow::Result<String> {
        if paths.is_empty() {
            anyhow::bail!("no files");
        }
        if !self.active(&dev.id, "files") || !self.ctx.core.peer_has_capability(&dev.id, "streams")
        {
            anyhow::bail!("device is not connected or does not support file transfer");
        }
        let mut metas = Vec::new();
        let mut files = Vec::new();
        for p in &paths {
            let meta = std::fs::metadata(p).map_err(|e| anyhow::anyhow!("{p}: {e}"))?;
            if !meta.is_file() {
                anyhow::bail!("{p}: not a regular file");
            }
            let name = Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".into());
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let mime = mime_for_name(&name).to_string();
            metas.push(pb::FileMeta {
                name: name.clone(),
                size: meta.len(),
                mime: mime.clone(),
                mtime_ms,
            });
            files.push(TransferFile {
                name,
                size: meta.len(),
                mime,
                bytes_done: 0,
                path: p.clone(),
                state: "pending".into(),
            });
        }
        let transfer_id = uuid::Uuid::new_v4().to_string();
        self.ctx.core.offer_files(&dev.id, &transfer_id, metas)?;
        let t = Transfer {
            transfer_id: transfer_id.clone(),
            direction: "out".into(),
            files,
            state: "offered".into(),
            error: String::new(),
            started_ms: tether_core::now_ms(),
        };
        lock(&dev.files).push(t);
        info!(
            "offered {} file(s) to {} as {transfer_id}",
            paths.len(),
            &dev.id[..8]
        );
        self.publish_transfer(dev, &transfer_id).await;
        let features = self.clone_arc();
        let dev2 = dev.clone();
        let tid = transfer_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(OFFER_TIMEOUT).await;
            let expired = {
                let mut st = lock(&dev2.files);
                match st.get_mut(&tid) {
                    Some(t) if t.state == "offered" => {
                        t.state = "cancelled".into();
                        t.error = "timeout".into();
                        for f in &mut t.files {
                            f.state = "cancelled".into();
                        }
                        true
                    }
                    _ => false,
                }
            };
            if expired {
                warn!("file offer {tid} not answered within 60 s; cancelling");
                features
                    .ctx
                    .core
                    .cancel_transfer(&dev2.id, &tid, WHOLE_TRANSFER, "timeout");
                features.publish_transfer(&dev2, &tid).await;
            }
        });
        Ok(transfer_id)
    }

    /// The phone answered our offer.
    pub async fn on_file_accepted(&self, dev: &Arc<DeviceState>, a: &pb::FileAccept) {
        let to_send: Vec<(u32, String, String, String)> = {
            let mut st = lock(&dev.files);
            let Some(t) = st.get_mut(&a.transfer_id) else {
                debug!("FileAccept for unknown transfer {}", a.transfer_id);
                return;
            };
            if t.direction != "out" || t.state != "offered" {
                return;
            }
            if !a.accepted {
                t.state = "rejected".into();
                t.error = if a.reason.is_empty() {
                    "rejected".into()
                } else {
                    a.reason.clone()
                };
                for f in &mut t.files {
                    f.state = "cancelled".into();
                }
                Vec::new()
            } else {
                t.state = "accepted".into();
                t.files
                    .iter()
                    .enumerate()
                    .map(|(i, f)| (i as u32, f.path.clone(), f.name.clone(), f.mime.clone()))
                    .collect()
            }
        };
        for (index, path, name, mime) in to_send {
            if let Err(e) = self.ctx.core.send_stream(
                &dev.id,
                OutgoingStream {
                    purpose: StreamPurpose::File,
                    ref_id: a.transfer_id.clone(),
                    index,
                    name,
                    mime,
                    source: StreamSource::File(path.into()),
                },
            ) {
                warn!("stream {index} of {} not queued: {e}", a.transfer_id);
            }
        }
        info!(
            "transfer {} {} by {}",
            a.transfer_id,
            if a.accepted { "accepted" } else { "rejected" },
            &dev.id[..8]
        );
        self.publish_transfer(dev, &a.transfer_id).await;
    }

    /// The phone offers files.
    pub async fn on_file_offered(&self, dev: &Arc<DeviceState>, o: &pb::FileOffer) {
        if o.transfer_id.is_empty() || o.files.is_empty() {
            warn!("malformed FileOffer from {}", &dev.id[..8]);
            return;
        }
        let files: Vec<TransferFile> = o
            .files
            .iter()
            .map(|f| TransferFile {
                name: sanitize_name(&f.name),
                size: f.size,
                mime: f.mime.clone(),
                bytes_done: 0,
                path: String::new(),
                state: "pending".into(),
            })
            .collect();
        let t = Transfer {
            transfer_id: o.transfer_id.clone(),
            direction: "in".into(),
            files,
            state: "offered".into(),
            error: String::new(),
            started_ms: tether_core::now_ms(),
        };
        lock(&dev.files).push(t.clone());
        info!(
            "{} offers {} file(s) ({} bytes) as {}",
            &dev.id[..8],
            t.files.len(),
            t.bytes_total(),
            o.transfer_id
        );
        self.publish_transfer(dev, &o.transfer_id).await;
        if self.ctx.config.get().auto_accept_files {
            if let Err(e) = self.accept_incoming(dev, &o.transfer_id, true).await {
                warn!("auto-accept of {} failed: {e:#}", o.transfer_id);
            }
            return;
        }
        if let Some(d) = self.daemon_iface().await {
            use crate::dbus::daemon::DaemonIfaceSignals;
            let files: Vec<(String, u64, String)> = t
                .files
                .iter()
                .map(|f| (f.name.clone(), f.size, f.mime.clone()))
                .collect();
            if let Err(e) = d
                .file_offered(
                    crate::dbus::device_path(&dev.id).into(),
                    o.transfer_id.clone(),
                    files,
                )
                .await
            {
                warn!("FileOffered signal: {e}");
            }
        }
        let features = self.clone_arc();
        let dev2 = dev.clone();
        let tid = o.transfer_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(OFFER_TIMEOUT).await;
            let still_offered = lock(&dev2.files)
                .get_mut(&tid)
                .is_some_and(|t| t.state == "offered");
            if still_offered {
                let _ = features.accept_incoming(&dev2, &tid, false).await;
            }
        });
    }

    /// Accept or reject an incoming offer (`AcceptFileOffer` or auto-accept).
    pub async fn accept_incoming(
        &self,
        dev: &Arc<DeviceState>,
        transfer_id: &str,
        accept: bool,
    ) -> anyhow::Result<()> {
        let files = {
            let mut st = lock(&dev.files);
            let t = st
                .get_mut(transfer_id)
                .ok_or_else(|| anyhow::anyhow!("unknown transfer {transfer_id}"))?;
            if t.direction != "in" || t.state != "offered" {
                anyhow::bail!("transfer {transfer_id} is not awaiting acceptance");
            }
            if accept {
                t.state = "accepted".into();
            } else {
                t.state = "rejected".into();
                t.error = "rejected".into();
                for f in &mut t.files {
                    f.state = "cancelled".into();
                }
            }
            t.files.clone()
        };
        if !accept {
            self.ctx
                .core
                .accept_files(&dev.id, transfer_id, false, "user")?;
            self.publish_transfer(dev, transfer_id).await;
            return Ok(());
        }
        let dir = self.ctx.config.get().download_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| anyhow::anyhow!("cannot create {}: {e}", dir.display()))?;
        for (i, f) in files.iter().enumerate() {
            let dest = unique_path(&dir.join(&f.name));
            self.ctx.core.expect_stream(
                &dev.id,
                ExpectedStream {
                    ref_id: transfer_id.to_string(),
                    index: i as u32,
                    expected_size: f.size,
                    dest,
                },
            );
        }
        self.ctx.core.accept_files(&dev.id, transfer_id, true, "")?;
        info!(
            "accepted transfer {transfer_id} from {} into {}",
            &dev.id[..8],
            dir.display()
        );
        self.publish_transfer(dev, transfer_id).await;
        Ok(())
    }

    /// A stream of a transfer started.
    pub async fn files_on_stream_started(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
        index: u32,
        _direction: StreamDirection,
        size: u64,
    ) {
        let known = {
            let mut st = lock(&dev.files);
            match st.get_mut(ref_id) {
                Some(t) => {
                    if let Some(f) = t.files.get_mut(index as usize) {
                        f.state = "running".into();
                        if f.size == 0 {
                            f.size = size;
                        }
                    }
                    if !t.is_terminal() {
                        t.state = "running".into();
                    }
                    true
                }
                None => false,
            }
        };
        if known {
            self.publish_transfer(dev, ref_id).await;
        }
    }

    /// Progress of a stream (already throttled to 500 ms by the core).
    pub async fn files_on_stream_progress(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
        index: u32,
        _direction: StreamDirection,
        bytes: u64,
        total: u64,
    ) {
        let known = {
            let mut st = lock(&dev.files);
            match st.get_mut(ref_id) {
                Some(t) => {
                    if let Some(f) = t.files.get_mut(index as usize) {
                        f.bytes_done = f.bytes_done.max(bytes);
                        if f.size == 0 {
                            f.size = total;
                        }
                    }
                    true
                }
                None => false,
            }
        };
        if known {
            self.publish_transfer(dev, ref_id).await;
        }
    }

    /// Peer-reported progress of a stream we send.
    pub async fn files_on_peer_progress(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
        index: u32,
        bytes: u64,
    ) {
        self.files_on_stream_progress(dev, ref_id, index, StreamDirection::Out, bytes, 0)
            .await;
    }

    /// A stream finished.
    pub async fn files_on_stream_finished(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
        index: u32,
        direction: StreamDirection,
        path: Option<&Path>,
        error: Option<&str>,
    ) {
        let received = {
            let mut st = lock(&dev.files);
            let Some(t) = st.get_mut(ref_id) else {
                return;
            };
            let mut received = None;
            if let Some(f) = t.files.get_mut(index as usize) {
                match error {
                    None => {
                        f.state = "done".into();
                        f.bytes_done = f.size;
                        if let Some(p) = path {
                            f.path = p.to_string_lossy().into_owned();
                            if direction == StreamDirection::In {
                                received = Some(f.path.clone());
                            }
                        }
                    }
                    Some(e) => {
                        f.state = if e == "cancelled" {
                            "cancelled".into()
                        } else {
                            "failed".into()
                        };
                        if t.error.is_empty() {
                            t.error = e.to_string();
                        }
                    }
                }
            }
            t.settle();
            received
        };
        self.publish_transfer(dev, ref_id).await;
        if let Some(p) = received {
            info!("received file {p}");
            device_signal!(self, &dev.id, file_received(p.clone()));
            if let Some(m) = &self.ctx.mirror {
                let name = self
                    .ctx
                    .core
                    .device(&dev.id)
                    .map(|d| d.name)
                    // Translators: stands in for the name of a phone when it is not known, as in "File received from phone".
                    .unwrap_or_else(|| gettext("phone"));
                m.post_file_received(&name, Path::new(&p)).await;
            }
        }
    }

    /// The peer cancelled (part of) a transfer.
    pub async fn files_on_transfer_cancelled(
        &self,
        dev: &Arc<DeviceState>,
        ref_id: &str,
        index: u32,
        reason: &str,
    ) {
        let known = {
            let mut st = lock(&dev.files);
            match st.get_mut(ref_id) {
                Some(t) => {
                    for (i, f) in t.files.iter_mut().enumerate() {
                        if (index == WHOLE_TRANSFER || i as u32 == index)
                            && !matches!(f.state.as_str(), "done")
                        {
                            f.state = "cancelled".into();
                        }
                    }
                    if index == WHOLE_TRANSFER && !t.is_terminal() {
                        t.state = "cancelled".into();
                    }
                    if t.error.is_empty() {
                        t.error = reason.to_string();
                    }
                    t.settle();
                    true
                }
                None => false,
            }
        };
        if known {
            self.publish_transfer(dev, ref_id).await;
        }
    }

    /// Cancel a transfer from this side.
    pub async fn cancel_transfer(
        &self,
        dev: &Arc<DeviceState>,
        transfer_id: &str,
    ) -> anyhow::Result<()> {
        {
            let mut st = lock(&dev.files);
            let t = st
                .get_mut(transfer_id)
                .ok_or_else(|| anyhow::anyhow!("unknown transfer {transfer_id}"))?;
            if t.is_terminal() {
                return Ok(());
            }
            t.state = "cancelled".into();
            t.error = "user".into();
            for f in &mut t.files {
                if f.state != "done" {
                    f.state = "cancelled".into();
                }
            }
        }
        self.ctx
            .core
            .cancel_transfer(&dev.id, transfer_id, WHOLE_TRANSFER, "user");
        self.publish_transfer(dev, transfer_id).await;
        Ok(())
    }

    /// Transfer dicts, newest first.
    pub fn transfers(&self, dev: &DeviceState) -> Vec<Dict> {
        lock(&dev.files).all().iter().map(transfer_dict).collect()
    }

    /// Offers that never got answered fail when the session drops.
    pub async fn files_on_disconnected(&self, dev: &Arc<DeviceState>) {
        let ids: Vec<String> = {
            let mut st = lock(&dev.files);
            let mut ids = Vec::new();
            for t in st.transfers.iter_mut() {
                if matches!(t.state.as_str(), "offered" | "accepted") {
                    t.state = "failed".into();
                    t.error = "disconnected".into();
                    for f in &mut t.files {
                        if f.state != "done" {
                            f.state = "failed".into();
                        }
                    }
                    ids.push(t.transfer_id.clone());
                }
            }
            ids
        };
        for id in ids {
            self.publish_transfer(dev, &id).await;
        }
    }
}
