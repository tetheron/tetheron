// SPDX-License-Identifier: GPL-3.0-or-later
//! Secondary streams (ADR-0014, docs/reference/protocol.md "Secondary streams").
//!
//! Bulk bytes travel on their own TLS connection: the side that has the bytes
//! dials, sends one `StreamOpen` frame (no `Hello`), writes exactly `size`
//! bytes and half-closes. The receiver maps `(peer, ref_id, index)` to an
//! expectation registered by a feature ([`crate::Core::expect_stream`]),
//! holds unknown streams for 10 s, enforces the announced size, writes to a
//! temporary name and renames on completion. At most four streams run per
//! peer and direction; the rest queue. Progress is published at most every
//! 500 ms per stream, both locally ([`Event::StreamProgress`]) and to the
//! peer (`TransferProgress`).

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rand::RngCore;
use tether_proto::v1::envelope::Msg;
use tether_proto::v1::{self as pb, StreamOpen, StreamPurpose};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsStream;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::core::Inner;
use crate::device::Event;
use crate::error::{Error, Result};
use crate::framing::{envelope, write_frame};
use crate::pairing::short_id;
use crate::session::InboundStream;

/// Streams running at once per peer and direction; senders queue beyond that.
pub const MAX_CONCURRENT_PER_PEER: usize = 4;
/// How long an inbound stream with an unknown `ref_id` waits for its control frame.
pub const UNKNOWN_STREAM_HOLD: Duration = Duration::from_secs(10);
/// Minimum spacing of progress reports per stream.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(500);
/// `TransferCancel.index` value meaning "the whole transfer".
pub const WHOLE_TRANSFER: u32 = u32::MAX;
/// Read/write chunk size.
const CHUNK: usize = 64 * 1024;
/// How long a sender waits for the receiver to close after half-closing.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(30);

/// Which way the bytes flow, from this endpoint's point of view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamDirection {
    /// We receive.
    In,
    /// We send.
    Out,
}

impl StreamDirection {
    /// `in` / `out` as used on D-Bus.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Out => "out",
        }
    }
}

/// Where the bytes of an outgoing stream come from.
pub enum StreamSource {
    /// A file on disk (size from metadata).
    File(PathBuf),
    /// In-memory bytes.
    Bytes(Vec<u8>),
    /// Any async reader that yields exactly `size` bytes.
    Reader {
        /// The reader.
        reader: Box<dyn AsyncRead + Send + Unpin>,
        /// Exact number of bytes it yields.
        size: u64,
    },
}

impl fmt::Debug for StreamSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(p) => f.debug_tuple("File").field(p).finish(),
            Self::Bytes(b) => f.debug_tuple("Bytes").field(&b.len()).finish(),
            Self::Reader { size, .. } => f.debug_struct("Reader").field("size", size).finish(),
        }
    }
}

/// A stream to send to a peer.
#[derive(Debug)]
pub struct OutgoingStream {
    /// What the bytes are.
    pub purpose: StreamPurpose,
    /// Transfer / request id this stream belongs to.
    pub ref_id: String,
    /// Index within the transfer.
    pub index: u32,
    /// File name hint (may be empty).
    pub name: String,
    /// Content type hint (may be empty).
    pub mime: String,
    /// The bytes.
    pub source: StreamSource,
}

/// A stream a feature expects from a peer.
#[derive(Clone, Debug)]
pub struct ExpectedStream {
    /// Transfer / request id.
    pub ref_id: String,
    /// Index within the transfer.
    pub index: u32,
    /// Size announced on the control connection; `0` = unknown (the
    /// `StreamOpen.size` is then trusted). A larger `StreamOpen.size` is rejected.
    pub expected_size: u64,
    /// Final path of the received file. Bytes go to a temporary name next to
    /// it; the name is made unique again right before the rename.
    pub dest: PathBuf,
}

/// Identity of one stream.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct StreamKey {
    peer: String,
    ref_id: String,
    index: u32,
}

struct Held {
    inbound: InboundStream,
    arrived: Instant,
}

struct Active {
    direction: StreamDirection,
    cancel: CancellationToken,
}

#[derive(Default)]
struct StreamState {
    expected: HashMap<StreamKey, ExpectedStream>,
    held: HashMap<StreamKey, Held>,
    active: HashMap<StreamKey, Active>,
    in_queue: HashMap<String, VecDeque<(StreamKey, InboundStream, ExpectedStream)>>,
    in_running: HashMap<String, usize>,
    out_queue: HashMap<String, VecDeque<OutgoingStream>>,
    out_running: HashMap<String, usize>,
}

/// Counters of a peer's streams, for UIs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamCounts {
    /// Inbound streams receiving right now.
    pub running_in: usize,
    /// Outbound streams sending right now.
    pub running_out: usize,
    /// Inbound streams waiting for a slot.
    pub queued_in: usize,
    /// Outbound streams waiting for a slot.
    pub queued_out: usize,
    /// Inbound streams waiting for their control frame.
    pub held: usize,
}

/// Bookkeeping of all streams (owned by the core).
#[derive(Default)]
pub(crate) struct StreamManager {
    state: Mutex<StreamState>,
}

impl StreamManager {
    fn lock(&self) -> MutexGuard<'_, StreamState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Current counters for `peer`.
    pub(crate) fn counts(&self, peer: &str) -> StreamCounts {
        let st = self.lock();
        StreamCounts {
            running_in: st.in_running.get(peer).copied().unwrap_or(0),
            running_out: st.out_running.get(peer).copied().unwrap_or(0),
            queued_in: st.in_queue.get(peer).map(|q| q.len()).unwrap_or(0),
            queued_out: st.out_queue.get(peer).map(|q| q.len()).unwrap_or(0),
            held: st.held.keys().filter(|k| k.peer == peer).count(),
        }
    }
}

/// Reduce a name from the wire to a safe base name: no path separators, no
/// leading dots, no control characters; `file` if nothing is left.
pub fn sanitize_name(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>();
    let trimmed = base.trim().trim_start_matches('.').trim();
    if trimmed.is_empty() || trimmed == ".." {
        "file".to_string()
    } else {
        trimmed.chars().take(200).collect()
    }
}

/// Return `path` if nothing exists there, otherwise `name (2).ext`, `name (3).ext`, …
pub fn unique_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 2..10_000u32 {
        let candidate = parent.join(format!("{stem} ({n}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}-{}{ext}", crate::now_ms()))
}

fn temp_path_for(dest: &Path) -> PathBuf {
    let parent = dest.parent().map(Path::to_path_buf).unwrap_or_default();
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let mut r = [0u8; 4];
    rand::rngs::OsRng.fill_bytes(&mut r);
    parent.join(format!(".{name}.{}.part", hex::encode(r)))
}

fn purpose_name(p: i32) -> &'static str {
    match StreamPurpose::try_from(p) {
        Ok(StreamPurpose::File) => "FILE",
        Ok(StreamPurpose::Attachment) => "ATTACHMENT",
        Ok(StreamPurpose::Video) => "VIDEO",
        Ok(StreamPurpose::Audio) => "AUDIO",
        Ok(StreamPurpose::Blob) => "BLOB",
        Ok(StreamPurpose::Media) => "MEDIA",
        _ => "UNSPECIFIED",
    }
}

impl Inner {
    fn emit(&self, ev: Event) {
        self.lock().devices.emit(ev);
    }

    fn send_control(&self, peer: &str, msg: Msg) {
        if let Some(s) = self.lock().session_for(peer) {
            s.send(msg);
        }
    }

    /// A secondary connection arrived with a `StreamOpen` header (the caller
    /// verified that the peer is paired).
    pub(crate) fn on_inbound_stream(self: &Arc<Self>, inbound: InboundStream) {
        if inbound.open.ref_id.is_empty() {
            warn!(
                "stream from {} without ref_id; closing",
                short_id(&inbound.peer_id)
            );
            return;
        }
        let key = StreamKey {
            peer: inbound.peer_id.clone(),
            ref_id: inbound.open.ref_id.clone(),
            index: inbound.open.index,
        };
        debug!(
            "inbound {} stream {}#{} ({} bytes) from {} at {}",
            purpose_name(inbound.open.purpose),
            key.ref_id,
            key.index,
            inbound.open.size,
            short_id(&key.peer),
            inbound.remote
        );
        let open = inbound.open.clone();
        let mut st = self.streams.lock();
        if let Some(exp) = st.expected.remove(&key) {
            drop(st);
            self.start_incoming(key, inbound, exp);
            return;
        }
        st.held.insert(
            key.clone(),
            Held {
                inbound,
                arrived: Instant::now(),
            },
        );
        drop(st);
        self.emit(Event::StreamOffered {
            device_id: key.peer.clone(),
            open,
        });
        let inner = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(UNKNOWN_STREAM_HOLD).await;
            let mut st = inner.streams.lock();
            let expired = st
                .held
                .get(&key)
                .is_some_and(|h| h.arrived.elapsed() >= UNKNOWN_STREAM_HOLD);
            if expired {
                st.held.remove(&key);
                debug!(
                    "no control frame for stream {}#{} from {} within {:?}; closing",
                    key.ref_id,
                    key.index,
                    short_id(&key.peer),
                    UNKNOWN_STREAM_HOLD
                );
            }
        });
    }

    /// A feature announces that it expects a stream from `peer`.
    pub(crate) fn expect_stream(self: &Arc<Self>, peer: &str, exp: ExpectedStream) {
        let key = StreamKey {
            peer: peer.to_string(),
            ref_id: exp.ref_id.clone(),
            index: exp.index,
        };
        let mut st = self.streams.lock();
        if let Some(held) = st.held.remove(&key) {
            drop(st);
            self.start_incoming(key, held.inbound, exp);
        } else {
            st.expected.insert(key, exp);
        }
    }

    /// Run or queue an inbound stream that has an expectation.
    fn start_incoming(
        self: &Arc<Self>,
        key: StreamKey,
        inbound: InboundStream,
        exp: ExpectedStream,
    ) {
        let cancel = CancellationToken::new();
        {
            let mut st = self.streams.lock();
            let running = st.in_running.entry(key.peer.clone()).or_insert(0);
            if *running >= MAX_CONCURRENT_PER_PEER {
                debug!(
                    "queueing inbound stream {}#{} from {} ({} running)",
                    key.ref_id,
                    key.index,
                    short_id(&key.peer),
                    running
                );
                st.in_queue
                    .entry(key.peer.clone())
                    .or_default()
                    .push_back((key, inbound, exp));
                return;
            }
            *running += 1;
            st.active.insert(
                key.clone(),
                Active {
                    direction: StreamDirection::In,
                    cancel: cancel.clone(),
                },
            );
        }
        let inner = self.clone();
        tokio::spawn(async move {
            inner.run_incoming(&key, inbound, exp, cancel).await;
            let next = {
                let mut st = inner.streams.lock();
                st.active.remove(&key);
                if let Some(r) = st.in_running.get_mut(&key.peer) {
                    *r = r.saturating_sub(1);
                }
                st.in_queue.get_mut(&key.peer).and_then(|q| q.pop_front())
            };
            if let Some((k, i, e)) = next {
                inner.start_incoming(k, i, e);
            }
        });
    }

    async fn run_incoming(
        self: &Arc<Self>,
        key: &StreamKey,
        inbound: InboundStream,
        exp: ExpectedStream,
        cancel: CancellationToken,
    ) {
        let InboundStream {
            open, mut stream, ..
        } = inbound;
        let finish = |path: Option<PathBuf>, error: Option<String>| Event::StreamFinished {
            device_id: key.peer.clone(),
            ref_id: key.ref_id.clone(),
            index: key.index,
            direction: StreamDirection::In,
            path,
            error,
        };
        if exp.expected_size > 0 && open.size > exp.expected_size {
            warn!(
                "rejecting stream {}#{} from {}: {} bytes announced, control frame said {}",
                key.ref_id,
                key.index,
                short_id(&key.peer),
                open.size,
                exp.expected_size
            );
            self.send_control(
                &key.peer,
                Msg::TransferCancel(pb::TransferCancel {
                    ref_id: key.ref_id.clone(),
                    index: key.index,
                    reason: "error:size exceeds announced size".into(),
                }),
            );
            let _ = stream.shutdown().await;
            self.emit(finish(None, Some("size exceeds announced size".into())));
            return;
        }
        let total = open.size;
        self.emit(Event::StreamStarted {
            device_id: key.peer.clone(),
            ref_id: key.ref_id.clone(),
            index: key.index,
            direction: StreamDirection::In,
            size: total,
            name: open.name.clone(),
            mime: open.mime.clone(),
        });

        let result = self
            .receive_to_file(key, &mut stream, total, &exp.dest, &cancel)
            .await;
        let _ = tokio::time::timeout(Duration::from_secs(2), stream.shutdown()).await;
        match result {
            Ok(path) => {
                info!(
                    "received stream {}#{} from {}: {} bytes -> {}",
                    key.ref_id,
                    key.index,
                    short_id(&key.peer),
                    total,
                    path.display()
                );
                self.emit(Event::StreamProgress {
                    device_id: key.peer.clone(),
                    ref_id: key.ref_id.clone(),
                    index: key.index,
                    direction: StreamDirection::In,
                    bytes: total,
                    total,
                });
                self.send_control(
                    &key.peer,
                    Msg::TransferProgress(pb::TransferProgress {
                        ref_id: key.ref_id.clone(),
                        index: key.index,
                        bytes: total,
                    }),
                );
                self.emit(finish(Some(path), None));
            }
            Err(e) => {
                debug!(
                    "stream {}#{} from {} failed: {e}",
                    key.ref_id,
                    key.index,
                    short_id(&key.peer)
                );
                self.emit(finish(None, Some(e.to_string())));
            }
        }
    }

    async fn receive_to_file(
        &self,
        key: &StreamKey,
        stream: &mut TlsStream<TcpStream>,
        total: u64,
        dest: &Path,
        cancel: &CancellationToken,
    ) -> Result<PathBuf> {
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let tmp = temp_path_for(dest);
        let mut file = tokio::fs::File::create(&tmp).await?;
        let copy = async {
            let mut buf = vec![0u8; CHUNK];
            let mut received = 0u64;
            let mut last_report = Instant::now();
            while received < total {
                // Compare as u64 first: the size is the peer's, and a cast to a
                // 32-bit usize before `min` could truncate it to 0.
                let want = (total - received).min(CHUNK as u64) as usize;
                let n = stream.read(&mut buf[..want]).await?;
                if n == 0 {
                    return Err(Error::Protocol(format!(
                        "stream ended after {received} of {total} bytes"
                    )));
                }
                file.write_all(&buf[..n]).await?;
                received += n as u64;
                if last_report.elapsed() >= PROGRESS_INTERVAL && received < total {
                    last_report = Instant::now();
                    self.emit(Event::StreamProgress {
                        device_id: key.peer.clone(),
                        ref_id: key.ref_id.clone(),
                        index: key.index,
                        direction: StreamDirection::In,
                        bytes: received,
                        total,
                    });
                    self.send_control(
                        &key.peer,
                        Msg::TransferProgress(pb::TransferProgress {
                            ref_id: key.ref_id.clone(),
                            index: key.index,
                            bytes: received,
                        }),
                    );
                }
            }
            file.flush().await?;
            Ok::<(), Error>(())
        };
        let outcome = tokio::select! {
            r = copy => r,
            _ = cancel.cancelled() => Err(Error::Cancelled),
        };
        drop(file);
        match outcome {
            Ok(()) => {
                let final_path = unique_path(dest);
                tokio::fs::rename(&tmp, &final_path).await?;
                Ok(final_path)
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                Err(e)
            }
        }
    }

    /// Queue an outgoing stream to `peer`.
    pub(crate) fn send_stream(self: &Arc<Self>, peer: &str, out: OutgoingStream) -> Result<()> {
        if out.ref_id.is_empty() {
            return Err(Error::Protocol("stream ref_id must not be empty".into()));
        }
        if self.lock().devices.get(peer).is_none() {
            return Err(Error::UnknownDevice(peer.into()));
        }
        self.streams
            .lock()
            .out_queue
            .entry(peer.to_string())
            .or_default()
            .push_back(out);
        self.pump_outgoing(peer);
        Ok(())
    }

    fn pump_outgoing(self: &Arc<Self>, peer: &str) {
        let mut to_run = Vec::new();
        {
            let mut st = self.streams.lock();
            let running = st.out_running.entry(peer.to_string()).or_insert(0);
            let mut slots = MAX_CONCURRENT_PER_PEER.saturating_sub(*running);
            let mut started = 0usize;
            if let Some(q) = st.out_queue.get_mut(peer) {
                while slots > 0 {
                    let Some(out) = q.pop_front() else { break };
                    slots -= 1;
                    started += 1;
                    to_run.push(out);
                }
            }
            if let Some(r) = st.out_running.get_mut(peer) {
                *r += started;
            }
            for out in &to_run {
                st.active.insert(
                    StreamKey {
                        peer: peer.to_string(),
                        ref_id: out.ref_id.clone(),
                        index: out.index,
                    },
                    Active {
                        direction: StreamDirection::Out,
                        cancel: CancellationToken::new(),
                    },
                );
            }
        }
        for out in to_run {
            let key = StreamKey {
                peer: peer.to_string(),
                ref_id: out.ref_id.clone(),
                index: out.index,
            };
            let cancel = self
                .streams
                .lock()
                .active
                .get(&key)
                .map(|a| a.cancel.clone())
                .unwrap_or_default();
            let inner = self.clone();
            tokio::spawn(async move {
                inner.run_outgoing(&key, out, cancel).await;
                {
                    let mut st = inner.streams.lock();
                    st.active.remove(&key);
                    if let Some(r) = st.out_running.get_mut(&key.peer) {
                        *r = r.saturating_sub(1);
                    }
                }
                inner.pump_outgoing(&key.peer);
            });
        }
    }

    async fn run_outgoing(
        self: &Arc<Self>,
        key: &StreamKey,
        out: OutgoingStream,
        cancel: CancellationToken,
    ) {
        let finish = |error: Option<String>| Event::StreamFinished {
            device_id: key.peer.clone(),
            ref_id: key.ref_id.clone(),
            index: key.index,
            direction: StreamDirection::Out,
            path: None,
            error,
        };
        let (mut reader, size): (Box<dyn AsyncRead + Send + Unpin>, u64) = match out.source {
            StreamSource::File(path) => match tokio::fs::File::open(&path).await {
                Ok(f) => match f.metadata().await {
                    Ok(m) => (Box::new(f), m.len()),
                    Err(e) => {
                        self.fail_outgoing(key, &format!("error:{e}"));
                        self.emit(finish(Some(e.to_string())));
                        return;
                    }
                },
                Err(e) => {
                    warn!(
                        "cannot open {} for stream {}#{}: {e}",
                        path.display(),
                        key.ref_id,
                        key.index
                    );
                    let reason = if e.kind() == std::io::ErrorKind::NotFound {
                        "not_found".to_string()
                    } else {
                        format!("error:{e}")
                    };
                    self.fail_outgoing(key, &reason);
                    self.emit(finish(Some(e.to_string())));
                    return;
                }
            },
            StreamSource::Bytes(b) => {
                let len = b.len() as u64;
                (Box::new(std::io::Cursor::new(b)), len)
            }
            StreamSource::Reader { reader, size } => (reader, size),
        };

        let addrs = self
            .lock()
            .devices
            .get(&key.peer)
            .map(|d| d.addrs)
            .unwrap_or_default();
        if addrs.is_empty() {
            self.fail_outgoing(key, "error:peer address unknown");
            self.emit(finish(Some("peer address unknown".into())));
            return;
        }
        let mut stream = None;
        for addr in addrs {
            match self.dial_stream(addr, &key.peer).await {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) => debug!("stream dial {addr} for {}: {e}", short_id(&key.peer)),
            }
        }
        let Some(mut stream) = stream else {
            self.fail_outgoing(key, "error:peer unreachable");
            self.emit(finish(Some("peer unreachable".into())));
            return;
        };
        let open = StreamOpen {
            purpose: out.purpose as i32,
            ref_id: key.ref_id.clone(),
            index: key.index,
            size,
            name: out.name.clone(),
            mime: out.mime.clone(),
        };
        if let Err(e) = write_frame(&mut stream, &envelope(1, Msg::StreamOpen(open))).await {
            self.emit(finish(Some(e.to_string())));
            return;
        }
        self.emit(Event::StreamStarted {
            device_id: key.peer.clone(),
            ref_id: key.ref_id.clone(),
            index: key.index,
            direction: StreamDirection::Out,
            size,
            name: out.name.clone(),
            mime: out.mime.clone(),
        });

        let copy = async {
            let mut buf = vec![0u8; CHUNK];
            let mut sent = 0u64;
            let mut last_report = Instant::now();
            while sent < size {
                // Compare as u64 first: the size is the peer's, and a cast to a
                // 32-bit usize before `min` could truncate it to 0.
                let want = (size - sent).min(CHUNK as u64) as usize;
                let n = reader.read(&mut buf[..want]).await?;
                if n == 0 {
                    return Err(Error::Protocol(format!(
                        "source ended after {sent} of {size} bytes"
                    )));
                }
                stream.write_all(&buf[..n]).await?;
                sent += n as u64;
                if last_report.elapsed() >= PROGRESS_INTERVAL && sent < size {
                    last_report = Instant::now();
                    self.emit(Event::StreamProgress {
                        device_id: key.peer.clone(),
                        ref_id: key.ref_id.clone(),
                        index: key.index,
                        direction: StreamDirection::Out,
                        bytes: sent,
                        total: size,
                    });
                }
            }
            stream.flush().await?;
            Ok::<(), Error>(())
        };
        let outcome = tokio::select! {
            r = copy => r,
            _ = cancel.cancelled() => Err(Error::Cancelled),
        };
        match outcome {
            Ok(()) => {
                // Half-close, then wait for the receiver to finish reading and close.
                let _ = stream.shutdown().await;
                let mut sink = [0u8; 1024];
                let drain = async {
                    while let Ok(n) = stream.read(&mut sink).await {
                        if n == 0 {
                            break;
                        }
                    }
                };
                let _ = tokio::time::timeout(DRAIN_TIMEOUT, drain).await;
                info!(
                    "sent stream {}#{} to {}: {} bytes",
                    key.ref_id,
                    key.index,
                    short_id(&key.peer),
                    size
                );
                self.emit(Event::StreamProgress {
                    device_id: key.peer.clone(),
                    ref_id: key.ref_id.clone(),
                    index: key.index,
                    direction: StreamDirection::Out,
                    bytes: size,
                    total: size,
                });
                self.emit(finish(None));
            }
            Err(e) => {
                debug!(
                    "outgoing stream {}#{} to {} failed: {e}",
                    key.ref_id,
                    key.index,
                    short_id(&key.peer)
                );
                drop(stream);
                self.emit(finish(Some(e.to_string())));
            }
        }
    }

    /// Tell the peer we cannot provide a stream it is waiting for.
    fn fail_outgoing(&self, key: &StreamKey, reason: &str) {
        self.send_control(
            &key.peer,
            Msg::TransferCancel(pb::TransferCancel {
                ref_id: key.ref_id.clone(),
                index: key.index,
                reason: reason.to_string(),
            }),
        );
    }

    /// Stop streams matching `(peer, ref_id, index)` (`index == WHOLE_TRANSFER`
    /// = all indices), locally and, if `notify_peer`, with a `TransferCancel`.
    pub(crate) fn cancel_stream(
        self: &Arc<Self>,
        peer: &str,
        ref_id: &str,
        index: u32,
        reason: &str,
        notify_peer: bool,
    ) {
        let matches = |k: &StreamKey| {
            k.peer == peer && k.ref_id == ref_id && (index == WHOLE_TRANSFER || k.index == index)
        };
        {
            let mut st = self.streams.lock();
            for (k, a) in st.active.iter() {
                if matches(k) {
                    debug!(
                        "cancelling {:?} stream {}#{} with {} ({reason})",
                        a.direction,
                        k.ref_id,
                        k.index,
                        short_id(&k.peer)
                    );
                    a.cancel.cancel();
                }
            }
            st.expected.retain(|k, _| !matches(k));
            st.held.retain(|k, _| !matches(k));
            if let Some(q) = st.in_queue.get_mut(peer) {
                q.retain(|(k, _, _)| !matches(k));
            }
            if let Some(q) = st.out_queue.get_mut(peer) {
                q.retain(|o| {
                    !(o.ref_id == ref_id && (index == WHOLE_TRANSFER || o.index == index))
                });
            }
        }
        if notify_peer {
            self.send_control(
                peer,
                Msg::TransferCancel(pb::TransferCancel {
                    ref_id: ref_id.to_string(),
                    index,
                    reason: reason.to_string(),
                }),
            );
        }
    }

    /// `TransferCancel` from the peer.
    pub(crate) fn on_transfer_cancel(self: &Arc<Self>, peer: &str, tc: pb::TransferCancel) {
        info!(
            "{} cancelled transfer {}#{}: {}",
            short_id(peer),
            tc.ref_id,
            if tc.index == WHOLE_TRANSFER {
                "*".to_string()
            } else {
                tc.index.to_string()
            },
            tc.reason
        );
        self.cancel_stream(peer, &tc.ref_id, tc.index, &tc.reason, false);
        self.emit(Event::TransferCancelled {
            device_id: peer.to_string(),
            ref_id: tc.ref_id,
            index: tc.index,
            reason: tc.reason,
        });
    }

    /// `TransferProgress` from the peer (about a stream we are sending).
    pub(crate) fn on_transfer_progress(&self, peer: &str, tp: pb::TransferProgress) {
        self.emit(Event::TransferProgress {
            device_id: peer.to_string(),
            ref_id: tp.ref_id,
            index: tp.index,
            bytes: tp.bytes,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize_name("photo.jpg"), "photo.jpg");
        assert_eq!(sanitize_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_name("C:\\Users\\x\\report.pdf"), "report.pdf");
        assert_eq!(sanitize_name(".hidden"), "hidden");
        assert_eq!(sanitize_name("..."), "file");
        assert_eq!(sanitize_name(""), "file");
        assert_eq!(sanitize_name("a\u{0}b\n.txt"), "ab.txt");
        assert_eq!(sanitize_name("  spaced  "), "spaced");
    }

    #[test]
    fn unique_paths() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        assert_eq!(unique_path(&p), p);
        std::fs::write(&p, b"x").unwrap();
        let p2 = unique_path(&p);
        assert_eq!(p2, dir.path().join("a (2).txt"));
        std::fs::write(&p2, b"x").unwrap();
        assert_eq!(unique_path(&p), dir.path().join("a (3).txt"));
        let noext = dir.path().join("README");
        std::fs::write(&noext, b"x").unwrap();
        assert_eq!(unique_path(&noext), dir.path().join("README (2)"));
    }

    #[test]
    fn stream_open_test_vector() {
        // docs/reference/protocol.md "Test vectors (M2)".
        use prost::Message;
        let env = envelope(
            1,
            Msg::StreamOpen(StreamOpen {
                purpose: StreamPurpose::File as i32,
                ref_id: "t1".into(),
                index: 0,
                size: 5,
                name: "a.txt".into(),
                mime: String::new(),
            }),
        );
        let bytes = env.encode_to_vec();
        assert_eq!(
            hex::encode(&bytes),
            "0801e2030f0801120274312005".to_string() + "2a05612e747874"
        );
        assert_eq!(bytes.len(), 20);
        let mut framed = Vec::new();
        framed.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        framed.extend_from_slice(&bytes);
        assert_eq!(&framed[..4], &[0, 0, 0, 0x14]);
    }
}
