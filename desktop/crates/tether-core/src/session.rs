// SPDX-License-Identifier: GPL-3.0-or-later
//! One authenticated connection: `Hello` exchange, framed send/receive loop,
//! keepalive and idle timeout.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tether_proto::v1::{envelope::Msg, Hello, Ping, StreamOpen};
use tokio::io::{AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsStream;
use tokio_util::sync::CancellationToken;
use tracing::{debug, trace, warn};

use crate::device::DeviceKind;
use crate::error::{Error, Result};
use crate::framing::{
    envelope, read_frame_limited, write_frame, SeqCounter, MAX_FRAME_LEN, MAX_UNTRUSTED_FRAME_LEN,
};
use crate::pairing::is_device_id;
use crate::pairing::short_id;
use crate::tls::peer_fingerprint;

/// Send a `Ping` after this much outbound silence.
pub const PING_INTERVAL: Duration = Duration::from_secs(15);
/// Drop the connection after this much inbound silence.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(45);
/// The peer must send its first frame (`Hello` or `StreamOpen`) within this
/// time after the TLS handshake.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// Who dialled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// The peer connected to our listener.
    Inbound,
    /// We connected to the peer.
    Outbound,
}

/// What the peer announced in `Hello`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerInfo {
    /// Fingerprint of the peer certificate (== `Hello.device_id`).
    pub device_id: String,
    /// Peer name.
    pub name: String,
    /// Peer kind.
    pub kind: DeviceKind,
    /// Peer capabilities.
    pub capabilities: Vec<String>,
    /// Informational.
    pub app_version: String,
}

pub(crate) enum Outbound {
    Frame(Box<Msg>),
    Close,
}

/// Handle to a live session, shared between the core and the I/O tasks.
#[derive(Debug)]
pub struct SessionHandle {
    /// Process-unique id.
    pub id: u64,
    /// Peer identity.
    pub peer: PeerInfo,
    /// Peer leaf certificate (DER), persisted on pairing.
    pub peer_cert_der: Vec<u8>,
    /// Who dialled.
    pub direction: Direction,
    /// Remote socket address.
    pub remote: SocketAddr,
    /// When the `Hello` exchange completed.
    pub established: Instant,
    paired: AtomicBool,
    unpair_notified: AtomicBool,
    tx: mpsc::UnboundedSender<Outbound>,
    cancel: CancellationToken,
}

impl SessionHandle {
    /// Returns true the first time it is called for this session. Used to send a
    /// single `Unpair` to a peer that still believes it is paired with us.
    pub fn notify_unpaired_once(&self) -> bool {
        !self.unpair_notified.swap(true, Ordering::SeqCst)
    }
    /// Queue a frame. Returns false if the session is closing.
    pub fn send(&self, msg: Msg) -> bool {
        self.tx.send(Outbound::Frame(Box::new(msg))).is_ok()
    }
    /// Close after flushing queued frames.
    pub fn close_after_flush(&self) {
        let _ = self.tx.send(Outbound::Close);
    }
    /// Close immediately.
    pub fn close(&self) {
        self.cancel.cancel();
    }
    /// Whether closing has begun.
    pub fn is_closed(&self) -> bool {
        self.cancel.is_cancelled()
    }
    /// Whether the peer matched a trusted record (or pairing completed).
    pub fn is_paired(&self) -> bool {
        self.paired.load(Ordering::SeqCst)
    }
    /// Update the paired flag.
    pub fn set_paired(&self, paired: bool) {
        self.paired.store(paired, Ordering::SeqCst);
    }
    /// Largest frame accepted from the peer right now: 64 KiB until it is
    /// trusted, 4 MiB afterwards. Read per frame, so the limit rises on this
    /// session the moment pairing completes.
    pub fn frame_limit(&self) -> u32 {
        if self.is_paired() {
            MAX_FRAME_LEN
        } else {
            MAX_UNTRUSTED_FRAME_LEN
        }
    }
}

/// Frames an unpaired session may carry.
pub fn is_allowed_unpaired(msg: &Msg) -> bool {
    matches!(
        msg,
        Msg::Hello(_)
            | Msg::Ping(_)
            | Msg::Pong(_)
            | Msg::PairRequest(_)
            | Msg::PairResponse(_)
            | Msg::PairReveal(_)
            | Msg::PairConfirm(_)
            | Msg::PairReject(_)
            | Msg::Unpair(_)
    )
}

/// Receives frames and lifecycle notifications from [`drive`].
pub(crate) trait FrameHandler: Send + Sync + 'static {
    fn on_frame(&self, session: &Arc<SessionHandle>, msg: Msg);
    fn on_closed(&self, session: &Arc<SessionHandle>);
}

/// A connection that completed the `Hello` exchange but is not yet running.
pub(crate) struct Established {
    pub handle: Arc<SessionHandle>,
    reader: ReadHalf<TlsStream<TcpStream>>,
    writer: WriteHalf<TlsStream<TcpStream>>,
    rx: mpsc::UnboundedReceiver<Outbound>,
    seq: SeqCounter,
}

/// An inbound secondary stream: the peer sent `StreamOpen` instead of `Hello`
/// (docs/reference/protocol.md "Secondary streams"). Raw bytes follow on `stream`.
pub(crate) struct InboundStream {
    /// Fingerprint of the dialler's certificate.
    pub peer_id: String,
    /// The header frame.
    pub open: StreamOpen,
    /// The TLS connection, positioned at the first payload byte.
    pub stream: TlsStream<TcpStream>,
    /// Remote socket address.
    pub remote: SocketAddr,
}

/// What an accepted connection turned out to be.
pub(crate) enum Inbound {
    /// A control connection (`Hello` exchanged).
    Session(Established),
    /// A secondary stream.
    Stream(Box<InboundStream>),
}

/// Frame limit for a peer whose certificate is or is not in the trust store.
pub(crate) fn frame_limit_for(trusted: bool) -> u32 {
    if trusted {
        MAX_FRAME_LEN
    } else {
        MAX_UNTRUSTED_FRAME_LEN
    }
}

/// We dialled: fingerprint the peer, send our `Hello`, read and validate
/// theirs. `is_trusted` tells whether a fingerprint is in the trust store; it
/// decides the size limit of the first frame.
pub(crate) async fn handshake_outbound(
    mut stream: TlsStream<TcpStream>,
    our_hello: Hello,
    remote: SocketAddr,
    session_id: u64,
    is_trusted: impl FnOnce(&str) -> bool,
) -> Result<Established> {
    let (fp, cert) = peer_fingerprint(stream.get_ref().1)?;
    let limit = frame_limit_for(is_trusted(&fp));
    let mut seq = SeqCounter::new();
    write_frame(&mut stream, &envelope(seq.advance(), Msg::Hello(our_hello))).await?;
    let env = tokio::time::timeout(HELLO_TIMEOUT, read_frame_limited(&mut stream, || limit))
        .await
        .map_err(|_| Error::HandshakeTimeout)??;
    let hello = match env.msg {
        Some(Msg::Hello(h)) => h,
        other => {
            return Err(Error::Protocol(format!(
                "expected Hello as first frame, got {}",
                msg_name(other.as_ref())
            )))
        }
    };
    finish_handshake(
        stream,
        hello,
        fp,
        cert,
        seq,
        Direction::Outbound,
        remote,
        session_id,
    )
}

/// The peer dialled: read its first frame before answering. A `Hello` starts a
/// session (we reply with ours); a `StreamOpen` is a secondary stream and gets
/// no `Hello` back. `fp` and `cert` come from [`peer_fingerprint`];
/// `first_frame_limit` is 64 KiB unless the certificate is trusted.
pub(crate) async fn accept_inbound(
    mut stream: TlsStream<TcpStream>,
    our_hello: Hello,
    remote: SocketAddr,
    session_id: u64,
    fp: String,
    cert: Vec<u8>,
    first_frame_limit: u32,
) -> Result<Inbound> {
    let env = tokio::time::timeout(
        HELLO_TIMEOUT,
        read_frame_limited(&mut stream, || first_frame_limit),
    )
    .await
    .map_err(|_| Error::HandshakeTimeout)??;
    match env.msg {
        Some(Msg::Hello(hello)) => {
            let mut seq = SeqCounter::new();
            write_frame(&mut stream, &envelope(seq.advance(), Msg::Hello(our_hello))).await?;
            finish_handshake(
                stream,
                hello,
                fp,
                cert,
                seq,
                Direction::Inbound,
                remote,
                session_id,
            )
            .map(Inbound::Session)
        }
        Some(Msg::StreamOpen(open)) => Ok(Inbound::Stream(Box::new(InboundStream {
            peer_id: fp,
            open,
            stream,
            remote,
        }))),
        other => Err(Error::Protocol(format!(
            "expected Hello or StreamOpen as first frame, got {}",
            msg_name(other.as_ref())
        ))),
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_handshake(
    stream: TlsStream<TcpStream>,
    hello: Hello,
    fp: String,
    cert: Vec<u8>,
    seq: SeqCounter,
    direction: Direction,
    remote: SocketAddr,
    session_id: u64,
) -> Result<Established> {
    if hello.protocol_version != tether_proto::PROTOCOL_VERSION {
        return Err(Error::Protocol(format!(
            "unsupported protocol version {}",
            hello.protocol_version
        )));
    }
    let announced = hello.device_id.to_ascii_lowercase();
    if !is_device_id(&announced) || announced != fp {
        return Err(Error::Protocol(format!(
            "Hello.device_id {} does not match certificate fingerprint {}",
            hello.device_id, fp
        )));
    }
    // The name is the peer's own text and is shown before it is trusted.
    let name = crate::limits::sanitize_name(&hello.name);
    let name = if name.is_empty() {
        short_id(&fp).to_string()
    } else {
        name
    };
    let peer = PeerInfo {
        device_id: fp,
        name,
        kind: DeviceKind::from_proto(hello.kind),
        capabilities: hello.capabilities,
        app_version: hello.app_version,
    };
    let (reader, writer) = tokio::io::split(stream);
    let (tx, rx) = mpsc::unbounded_channel();
    let handle = Arc::new(SessionHandle {
        id: session_id,
        peer,
        peer_cert_der: cert,
        direction,
        remote,
        established: Instant::now(),
        paired: AtomicBool::new(false),
        unpair_notified: AtomicBool::new(false),
        tx,
        cancel: CancellationToken::new(),
    });
    Ok(Established {
        handle,
        reader,
        writer,
        rx,
        seq,
    })
}

/// Run the reader and writer loops until the session closes, then notify the handler.
pub(crate) async fn drive<H: FrameHandler>(est: Established, handler: H) {
    let Established {
        handle,
        mut reader,
        mut writer,
        mut rx,
        mut seq,
    } = est;
    let cancel = handle.cancel.clone();

    let writer_handle = handle.clone();
    let writer_cancel = cancel.clone();
    let writer_task = tokio::spawn(async move {
        let mut last_sent = Instant::now();
        loop {
            let ping_at = tokio::time::sleep_until((last_sent + PING_INTERVAL).into());
            tokio::select! {
                _ = writer_cancel.cancelled() => break,
                out = rx.recv() => {
                    match out {
                        Some(Outbound::Frame(msg)) => {
                            trace!(session = writer_handle.id, "send {}", msg_name(Some(&msg)));
                            if let Err(e) = write_frame(&mut writer, &envelope(seq.advance(), *msg)).await {
                                debug!(session = writer_handle.id, "write failed: {e}");
                                break;
                            }
                            last_sent = Instant::now();
                        }
                        Some(Outbound::Close) | None => break,
                    }
                }
                _ = ping_at => {
                    let ping = Msg::Ping(Ping { ts_ms: crate::now_ms() });
                    if write_frame(&mut writer, &envelope(seq.advance(), ping)).await.is_err() {
                        break;
                    }
                    last_sent = Instant::now();
                }
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), writer.shutdown()).await;
        writer_cancel.cancel();
    });

    let mut last_seq = 0u64;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            res = tokio::time::timeout(
                IDLE_TIMEOUT,
                read_frame_limited(&mut reader, || handle.frame_limit()),
            ) => {
                match res {
                    Err(_) => {
                        debug!(session = handle.id, peer = %handle.peer.name, "idle timeout, dropping connection");
                        break;
                    }
                    Ok(Err(Error::Io(e))) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                        debug!(session = handle.id, peer = %handle.peer.name, "peer closed connection");
                        break;
                    }
                    Ok(Err(e)) => {
                        debug!(session = handle.id, peer = %handle.peer.name, "read failed: {e}");
                        break;
                    }
                    Ok(Ok(env)) => {
                        let expected = last_seq.wrapping_add(1);
                        if last_seq != 0 && env.seq != expected {
                            debug!(session = handle.id, "seq gap: expected {expected} got {}", env.seq);
                        }
                        last_seq = env.seq;
                        match env.msg {
                            Some(msg) => {
                                trace!(session = handle.id, "recv {}", msg_name(Some(&msg)));
                                handler.on_frame(&handle, msg);
                            }
                            None => warn!(session = handle.id, "empty envelope ignored"),
                        }
                    }
                }
            }
        }
    }
    cancel.cancel();
    let _ = writer_task.await;
    handler.on_closed(&handle);
}

/// Short name of a message for logs.
pub fn msg_name(msg: Option<&Msg>) -> &'static str {
    match msg {
        None => "<empty>",
        Some(Msg::Hello(_)) => "Hello",
        Some(Msg::Ping(_)) => "Ping",
        Some(Msg::Pong(_)) => "Pong",
        Some(Msg::Disconnect(_)) => "Disconnect",
        Some(Msg::PairRequest(_)) => "PairRequest",
        Some(Msg::PairResponse(_)) => "PairResponse",
        Some(Msg::PairReveal(_)) => "PairReveal",
        Some(Msg::PairConfirm(_)) => "PairConfirm",
        Some(Msg::PairReject(_)) => "PairReject",
        Some(Msg::Unpair(_)) => "Unpair",
        Some(Msg::DeviceInfo(_)) => "DeviceInfo",
        Some(Msg::Battery(_)) => "Battery",
        Some(Msg::NotificationPosted(_)) => "NotificationPosted",
        Some(Msg::NotificationRemoved(_)) => "NotificationRemoved",
        Some(Msg::NotificationAction(_)) => "NotificationActionRequest",
        Some(Msg::NotificationDismiss(_)) => "NotificationDismiss",
        Some(Msg::BlobRequest(_)) => "BlobRequest",
        Some(Msg::Blob(_)) => "Blob",
        Some(Msg::StreamOpen(_)) => "StreamOpen",
        Some(Msg::ConversationsRequest(_)) => "ConversationsRequest",
        Some(Msg::ConversationList(_)) => "ConversationList",
        Some(Msg::MessagesRequest(_)) => "MessagesRequest",
        Some(Msg::Messages(_)) => "Messages",
        Some(Msg::MessageEvent(_)) => "MessageEvent",
        Some(Msg::SendMessage(_)) => "SendMessage",
        Some(Msg::SendMessageResult(_)) => "SendMessageResult",
        Some(Msg::AttachmentRequest(_)) => "AttachmentRequest",
        Some(Msg::ContactsRequest(_)) => "ContactsRequest",
        Some(Msg::ContactsDelta(_)) => "ContactsDelta",
        Some(Msg::ContactsChanged(_)) => "ContactsChanged",
        Some(Msg::MediaSessions(_)) => "MediaSessions",
        Some(Msg::MediaCommand(_)) => "MediaCommand",
        Some(Msg::PhoneVolume(_)) => "PhoneVolume",
        Some(Msg::SetPhoneVolume(_)) => "SetPhoneVolume",
        Some(Msg::DndState(_)) => "DndState",
        Some(Msg::SetDnd(_)) => "SetDnd",
        Some(Msg::RingPhone(_)) => "RingPhone",
        Some(Msg::Connectivity(_)) => "Connectivity",
        Some(Msg::Clipboard(_)) => "Clipboard",
        Some(Msg::ShareText(_)) => "ShareText",
        Some(Msg::FileOffer(_)) => "FileOffer",
        Some(Msg::FileAccept(_)) => "FileAccept",
        Some(Msg::TransferProgress(_)) => "TransferProgress",
        Some(Msg::TransferCancel(_)) => "TransferCancel",
        Some(Msg::MediaQuery(_)) => "MediaQuery",
        Some(Msg::MediaItems(_)) => "MediaItems",
        Some(Msg::ThumbnailRequest(_)) => "ThumbnailRequest",
        Some(Msg::Thumbnail(_)) => "Thumbnail",
        Some(Msg::MediaFetch(_)) => "MediaFetch",
        Some(Msg::MediaDelete(_)) => "MediaDelete",
        Some(Msg::MediaDeleteResult(_)) => "MediaDeleteResult",
        Some(Msg::MediaChanged(_)) => "MediaChanged",
        Some(Msg::CallState(_)) => "CallState",
        Some(Msg::CallCommand(_)) => "CallCommand",
        Some(Msg::CallCommandResult(_)) => "CallCommandResult",
        Some(Msg::CallLogRequest(_)) => "CallLogRequest",
        Some(Msg::CallLog(_)) => "CallLog",
        Some(Msg::CallLogChanged(_)) => "CallLogChanged",
        Some(Msg::BtIdentity(_)) => "BtIdentity",
        Some(Msg::BtRequest(_)) => "BtRequest",
        Some(Msg::AdbLink(_)) => "AdbLink",
        Some(Msg::AdbWifiState(_)) => "AdbWifiState",
        Some(Msg::AdbWifiRequest(_)) => "AdbWifiRequest",
        Some(Msg::AppListRequest(_)) => "AppListRequest",
        Some(Msg::AppList(_)) => "AppList",
        Some(Msg::AppListChanged(_)) => "AppListChanged",
    }
}

/// Capability a frame requires from the peer before we send it (`None` = always allowed).
pub fn required_capability(msg: &Msg) -> Option<&'static str> {
    Some(match msg {
        Msg::Hello(_)
        | Msg::Ping(_)
        | Msg::Pong(_)
        | Msg::PairRequest(_)
        | Msg::PairResponse(_)
        | Msg::PairReveal(_)
        | Msg::PairConfirm(_)
        | Msg::PairReject(_)
        | Msg::Unpair(_)
        | Msg::StreamOpen(_) => return None,
        Msg::Disconnect(_) => "disconnect",
        Msg::DeviceInfo(_) => "deviceinfo",
        Msg::Battery(_) => "battery",
        Msg::NotificationPosted(_)
        | Msg::NotificationRemoved(_)
        | Msg::NotificationAction(_)
        | Msg::NotificationDismiss(_) => "notifications",
        Msg::BlobRequest(_) | Msg::Blob(_) => "blobs",
        Msg::ConversationsRequest(_)
        | Msg::ConversationList(_)
        | Msg::MessagesRequest(_)
        | Msg::Messages(_)
        | Msg::MessageEvent(_)
        | Msg::SendMessage(_)
        | Msg::SendMessageResult(_) => "messages",
        Msg::AttachmentRequest(_) => "messages.mms",
        Msg::ContactsRequest(_) | Msg::ContactsDelta(_) | Msg::ContactsChanged(_) => "contacts",
        Msg::MediaSessions(_) | Msg::MediaCommand(_) => "media",
        Msg::PhoneVolume(_) | Msg::SetPhoneVolume(_) => "volume",
        Msg::DndState(_) | Msg::SetDnd(_) => "dnd",
        Msg::RingPhone(_) => "ring",
        Msg::Connectivity(_) => "connectivity",
        Msg::Clipboard(_) | Msg::ShareText(_) => "clipboard",
        Msg::FileOffer(_) | Msg::FileAccept(_) => "files",
        Msg::TransferProgress(_) | Msg::TransferCancel(_) => "streams",
        Msg::MediaQuery(_)
        | Msg::MediaItems(_)
        | Msg::ThumbnailRequest(_)
        | Msg::Thumbnail(_)
        | Msg::MediaFetch(_)
        | Msg::MediaDelete(_)
        | Msg::MediaDeleteResult(_)
        | Msg::MediaChanged(_) => "photos",
        Msg::CallCommand(c) if c.action == tether_proto::v1::CallAction::Dial as i32 => {
            "calls.dial"
        }
        Msg::CallState(_) | Msg::CallCommand(_) | Msg::CallCommandResult(_) => "calls",
        Msg::CallLogRequest(_) | Msg::CallLog(_) | Msg::CallLogChanged(_) => "calllog",
        Msg::BtIdentity(_) | Msg::BtRequest(_) => "bluetooth",
        Msg::AdbLink(_) | Msg::AdbWifiState(_) | Msg::AdbWifiRequest(_) => "enhance",
        Msg::AppListRequest(_) | Msg::AppList(_) | Msg::AppListChanged(_) => "apps",
    })
}

impl SessionHandle {
    /// Whether the peer announced `capability` in its `Hello`.
    pub fn has_capability(&self, capability: &str) -> bool {
        self.peer.capabilities.iter().any(|c| c == capability)
    }
}
