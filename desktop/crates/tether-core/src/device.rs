// SPDX-License-Identifier: GPL-3.0-or-later
//! Device registry and the asynchronous event bus consumed by the daemon.

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tether_proto::v1::{self as pb, NotificationPosted};
use tokio::sync::broadcast;

use crate::now_ms;
use crate::streams::StreamDirection;

/// A device is "reachable" if discovery saw it within this window.
pub const REACHABLE_WINDOW: Duration = Duration::from_secs(30);
/// Unpaired, idle devices are forgotten after this long.
pub const FORGET_AFTER: Duration = Duration::from_secs(5 * 60);
/// Maximum remembered addresses per device.
pub const MAX_ADDRS: usize = 8;

/// Kind of device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    /// A desktop or laptop.
    Desktop,
    /// A phone.
    Phone,
    /// A tablet.
    Tablet,
    /// Not announced.
    #[default]
    Unknown,
}

impl DeviceKind {
    /// From the protobuf enum value.
    pub fn from_proto(v: i32) -> Self {
        match pb::DeviceKind::try_from(v) {
            Ok(pb::DeviceKind::Desktop) => Self::Desktop,
            Ok(pb::DeviceKind::Phone) => Self::Phone,
            Ok(pb::DeviceKind::Tablet) => Self::Tablet,
            _ => Self::Unknown,
        }
    }
    /// To the protobuf enum value.
    pub fn to_proto(self) -> i32 {
        match self {
            Self::Desktop => pb::DeviceKind::Desktop as i32,
            Self::Phone => pb::DeviceKind::Phone as i32,
            Self::Tablet => pb::DeviceKind::Tablet as i32,
            Self::Unknown => pb::DeviceKind::Unspecified as i32,
        }
    }
    /// Lowercase name as used in TXT records and D-Bus.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Phone => "phone",
            Self::Tablet => "tablet",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for DeviceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DeviceKind {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        Ok(match s {
            "desktop" => Self::Desktop,
            "phone" => Self::Phone,
            "tablet" => Self::Tablet,
            _ => Self::Unknown,
        })
    }
}

/// Last reported battery state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryState {
    /// 0..=100.
    pub level: u32,
    /// Charger connected.
    pub charging: bool,
    /// Platform low-battery flag.
    pub low: bool,
}

/// Static information from `DeviceInfo`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceInfoState {
    /// Marketing model name.
    pub model: String,
    /// Manufacturer.
    pub manufacturer: String,
    /// e.g. "Android 14".
    pub os_version: String,
    /// Android SDK level if known.
    pub sdk_int: u32,
    /// May be empty.
    pub phone_number: String,
}

/// Pairing progress as exposed on D-Bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PairState {
    /// No pairing in progress and not paired.
    #[default]
    None,
    /// We sent `PairRequest`, waiting for `PairResponse`.
    RequestedByUs,
    /// The peer asked to pair and its `PairReveal` matched its commitment (or,
    /// before that, nothing: the state stays `None`); the SAS is known and the
    /// local user must confirm.
    RequestedByPeer,
    /// SAS known; waiting for the remaining confirmation(s).
    Confirming,
    /// Trusted record exists.
    Paired,
}

impl PairState {
    /// Lowercase snake-case name as used on D-Bus.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::RequestedByUs => "requested_by_us",
            Self::RequestedByPeer => "requested_by_peer",
            Self::Confirming => "confirming",
            Self::Paired => "paired",
        }
    }
}

impl fmt::Display for PairState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Snapshot of everything known about a peer.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// 64-hex device id.
    pub id: String,
    /// Peer name.
    pub name: String,
    /// Kind.
    pub kind: DeviceKind,
    /// Trusted record exists.
    pub paired: bool,
    /// Authenticated session up.
    pub connected: bool,
    /// Seen by discovery in the last 30 s.
    pub reachable: bool,
    /// Known addresses, most recent first.
    pub addrs: Vec<SocketAddr>,
    /// Battery if reported.
    pub battery: Option<BatteryState>,
    /// Device info if reported.
    pub info: Option<DeviceInfoState>,
    /// Peer's `Hello.capabilities`.
    pub capabilities: Vec<String>,
    /// Unix ms of the last discovery hit or frame.
    pub last_seen: u64,
    /// Pairing progress.
    pub pair_state: PairState,
    /// 6 digits while a SAS is being confirmed.
    pub sas: Option<String>,
    /// Auto-reconnect is paused after a `Disconnect` from either side (ADR-0012).
    pub held: bool,
}

impl Device {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            name: String::new(),
            kind: DeviceKind::Unknown,
            paired: false,
            connected: false,
            reachable: false,
            addrs: Vec::new(),
            battery: None,
            info: None,
            capabilities: Vec::new(),
            last_seen: now_ms(),
            pair_state: PairState::None,
            sas: None,
            held: false,
        }
    }

    /// Short id prefix for logs.
    pub fn short_id(&self) -> &str {
        &self.id[..self.id.len().min(8)]
    }
}

/// A phone notification plus the local icon paths.
#[derive(Clone, Debug, PartialEq)]
pub struct Notification {
    /// The wire message as received.
    pub posted: NotificationPosted,
    /// Cached notification icon, if any.
    pub icon_path: Option<PathBuf>,
    /// Cached app icon, if any.
    pub app_icon_path: Option<PathBuf>,
}

/// Events published on the core's broadcast bus.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Event {
    /// A new device appeared (discovered, connected or loaded from the trust store).
    DeviceAdded(String),
    /// A device was forgotten.
    DeviceRemoved(String),
    /// Any field of the device snapshot changed.
    DeviceChanged(String),
    /// The SAS for a pairing attempt is available and should be shown.
    PairingSasReady {
        /// Peer device id.
        device_id: String,
        /// 6 digits.
        sas: String,
        /// Whether this side sent the `PairRequest`.
        initiated_by_us: bool,
    },
    /// Pairing ended.
    PairingFinished {
        /// Peer device id.
        device_id: String,
        /// Whether the devices are now paired.
        success: bool,
        /// Empty on success, otherwise `user`, `timeout`, `mismatch`, `busy`, `disconnected`.
        reason: String,
    },
    /// A peer presented a valid QR proof; pairing will complete without a SAS.
    QrPairingStarted {
        /// Peer device id.
        device_id: String,
    },
    /// A notification was posted or updated (icons resolved when available).
    NotificationPosted {
        /// Peer device id.
        device_id: String,
        /// The notification.
        notification: Notification,
    },
    /// A notification disappeared on the phone.
    NotificationRemoved {
        /// Peer device id.
        device_id: String,
        /// Notification key.
        key: String,
        /// Android `REASON_*` or 0.
        reason: u32,
    },
    /// The peer asked us to trigger a notification action (we are the phone role).
    NotificationActionRequested {
        /// Peer device id.
        device_id: String,
        /// Notification key.
        key: String,
        /// Action index, -1 = content intent.
        index: i32,
        /// Reply text for remote-input actions.
        reply_text: String,
    },
    /// The peer asked us to dismiss a notification (we are the phone role).
    NotificationDismissRequested {
        /// Peer device id.
        device_id: String,
        /// Notification key.
        key: String,
    },
    /// The peer requested a blob we do not have cached; answer with [`crate::Core::send`].
    BlobRequested {
        /// Peer device id.
        device_id: String,
        /// SHA-256 hex.
        hash: String,
    },
    /// A blob was received and stored.
    BlobReceived {
        /// SHA-256 hex.
        hash: String,
        /// Path of the stored file (extension from the blob's mime type).
        path: PathBuf,
    },
    /// The peer sent `Disconnect`; the device is now held (ADR-0012).
    PeerDisconnected {
        /// Peer device id.
        device_id: String,
        /// Requested hold, 0 = until a user acts.
        hold_seconds: u32,
        /// `user`, `shutdown`, ...
        reason: String,
    },
    /// Answer to `ConversationsRequest`.
    ConversationList {
        /// Peer device id.
        device_id: String,
        /// The frame.
        list: pb::ConversationList,
    },
    /// Answer to `MessagesRequest`.
    Messages {
        /// Peer device id.
        device_id: String,
        /// The frame.
        messages: pb::Messages,
    },
    /// Live message change pushed by the phone.
    MessageEvent {
        /// Peer device id.
        device_id: String,
        /// The frame.
        event: pb::MessageEvent,
    },
    /// Result of a `SendMessage`.
    SendMessageResult {
        /// Peer device id.
        device_id: String,
        /// The frame.
        result: pb::SendMessageResult,
    },
    /// Answer (possibly partial) to `ContactsRequest`.
    ContactsDelta {
        /// Peer device id.
        device_id: String,
        /// The frame.
        delta: pb::ContactsDelta,
    },
    /// The phone's contacts changed; re-request.
    ContactsChanged {
        /// Peer device id.
        device_id: String,
    },
    /// Media sessions snapshot (first = active).
    MediaSessions {
        /// Peer device id.
        device_id: String,
        /// The frame.
        sessions: pb::MediaSessions,
    },
    /// Volume levels snapshot.
    PhoneVolume {
        /// Peer device id.
        device_id: String,
        /// The frame.
        volume: pb::PhoneVolume,
    },
    /// Do-not-disturb state.
    DndState {
        /// Peer device id.
        device_id: String,
        /// The frame.
        state: pb::DndState,
    },
    /// SIM / Wi-Fi / airplane state.
    Connectivity {
        /// Peer device id.
        device_id: String,
        /// The frame.
        info: pb::Connectivity,
    },
    /// The peer sent its clipboard text.
    ClipboardReceived {
        /// Peer device id.
        device_id: String,
        /// The frame.
        clipboard: pb::Clipboard,
    },
    /// The peer shared text or a URL.
    ShareReceived {
        /// Peer device id.
        device_id: String,
        /// The frame.
        share: pb::ShareText,
    },
    /// The peer offers files.
    FileOffered {
        /// Peer device id.
        device_id: String,
        /// The frame.
        offer: pb::FileOffer,
    },
    /// The peer answered our `FileOffer`.
    FileAccepted {
        /// Peer device id.
        device_id: String,
        /// The frame.
        accept: pb::FileAccept,
    },
    /// Answer to `MediaQuery`.
    MediaItems {
        /// Peer device id.
        device_id: String,
        /// The frame.
        items: pb::MediaItems,
    },
    /// Answer to `ThumbnailRequest`.
    Thumbnail {
        /// Peer device id.
        device_id: String,
        /// The frame.
        thumbnail: pb::Thumbnail,
    },
    /// Answer to `MediaDelete`.
    MediaDeleteResult {
        /// Peer device id.
        device_id: String,
        /// The frame.
        result: pb::MediaDeleteResult,
    },
    /// The phone's MediaStore changed.
    MediaChanged {
        /// Peer device id.
        device_id: String,
    },
    /// `CallState` from the phone (full list of current calls).
    CallState {
        /// Peer device id.
        device_id: String,
        /// The frame.
        state: pb::CallState,
    },
    /// Answer to a `CallCommand`.
    CallCommandResult {
        /// Peer device id.
        device_id: String,
        /// The frame.
        result: pb::CallCommandResult,
    },
    /// Answer to a `CallLogRequest`.
    CallLog {
        /// Peer device id.
        device_id: String,
        /// The frame.
        log: pb::CallLog,
    },
    /// New call log entries pushed by the phone.
    CallLogChanged {
        /// Peer device id.
        device_id: String,
        /// The frame.
        changed: pb::CallLogChanged,
    },
    /// The peer's Bluetooth identity (on connect and on change).
    BtIdentity {
        /// Peer device id.
        device_id: String,
        /// The frame.
        identity: pb::BtIdentity,
    },
    /// The phone echoed the one-time token it received through adb
    /// (`AdbLink`, capability `enhance`): the adb device that got the token
    /// and this paired session are the same phone.
    AdbLink {
        /// Peer device id.
        device_id: String,
        /// The echoed token.
        token: String,
    },
    /// The phone's launchable apps (`AppList`, capability `apps`).
    AppList {
        /// Peer device id.
        device_id: String,
        /// The frame.
        list: pb::AppList,
    },
    /// The phone's installed apps changed; ask again when the list matters.
    AppListChanged {
        /// Peer device id.
        device_id: String,
    },
    /// The phone's developer options / debugging switches (`AdbWifiState`).
    AdbWifiState {
        /// Peer device id.
        device_id: String,
        /// The frame.
        state: pb::AdbWifiState,
    },
    /// The peer asked us for something a phone normally answers (used when
    /// this endpoint plays the phone role: tests, `fake_phone`).
    PeerRequest {
        /// Peer device id.
        device_id: String,
        /// The request.
        request: PeerRequest,
    },
    /// An inbound secondary stream matched an expectation and started, or an
    /// outbound stream connected and started sending.
    StreamStarted {
        /// Peer device id.
        device_id: String,
        /// Transfer / request id.
        ref_id: String,
        /// Index within the transfer.
        index: u32,
        /// Direction.
        direction: StreamDirection,
        /// Total bytes.
        size: u64,
        /// Name hint from `StreamOpen` (incoming) or the local name (outgoing).
        name: String,
        /// Mime hint.
        mime: String,
    },
    /// Bytes moved on a stream (at most every 500 ms per stream, plus the final count).
    StreamProgress {
        /// Peer device id.
        device_id: String,
        /// Transfer / request id.
        ref_id: String,
        /// Index within the transfer.
        index: u32,
        /// Direction.
        direction: StreamDirection,
        /// Bytes transferred so far.
        bytes: u64,
        /// Total bytes.
        total: u64,
    },
    /// A stream ended. `path` is the final file for completed incoming
    /// streams; `error` is set when it failed or was cancelled.
    StreamFinished {
        /// Peer device id.
        device_id: String,
        /// Transfer / request id.
        ref_id: String,
        /// Index within the transfer.
        index: u32,
        /// Direction.
        direction: StreamDirection,
        /// Destination file of a completed incoming stream.
        path: Option<PathBuf>,
        /// Failure reason, `None` on success.
        error: Option<String>,
    },
    /// An inbound stream arrived that no feature expects yet; it is held for
    /// 10 s waiting for [`crate::Core::expect_stream`].
    StreamOffered {
        /// Peer device id.
        device_id: String,
        /// The `StreamOpen` header.
        open: pb::StreamOpen,
    },
    /// The peer reported progress on a stream we are sending.
    TransferProgress {
        /// Peer device id.
        device_id: String,
        /// Transfer / request id.
        ref_id: String,
        /// Index within the transfer.
        index: u32,
        /// Bytes the peer has received.
        bytes: u64,
    },
    /// The peer cancelled a transfer (or could not provide a requested stream).
    TransferCancelled {
        /// Peer device id.
        device_id: String,
        /// Transfer / request id.
        ref_id: String,
        /// Index, `u32::MAX` = whole transfer.
        index: u32,
        /// `user`, `not_found`, `error:<text>`.
        reason: String,
    },
}

/// A request frame received from the peer that this endpoint must answer in
/// the phone role (see [`Event::PeerRequest`]).
#[derive(Clone, Debug)]
pub enum PeerRequest {
    /// `ConversationsRequest`.
    Conversations(pb::ConversationsRequest),
    /// `MessagesRequest`.
    Messages(pb::MessagesRequest),
    /// `SendMessage`.
    SendMessage(pb::SendMessage),
    /// `AttachmentRequest`.
    Attachment(pb::AttachmentRequest),
    /// `ContactsRequest`.
    Contacts(pb::ContactsRequest),
    /// `MediaCommand`.
    MediaCommand(pb::MediaCommand),
    /// `SetPhoneVolume`.
    SetVolume(pb::SetPhoneVolume),
    /// `SetDnd`.
    SetDnd(pb::SetDnd),
    /// `RingPhone`.
    Ring(pb::RingPhone),
    /// `MediaQuery`.
    MediaQuery(pb::MediaQuery),
    /// `ThumbnailRequest`.
    Thumbnail(pb::ThumbnailRequest),
    /// `MediaFetch`.
    MediaFetch(pb::MediaFetch),
    /// `MediaDelete`.
    MediaDelete(pb::MediaDelete),
    /// `CallCommand`.
    CallCommand(pb::CallCommand),
    /// `CallLogRequest`.
    CallLog(pb::CallLogRequest),
    /// `BtRequest`.
    Bt(pb::BtRequest),
    /// `AdbWifiRequest`.
    AdbWifi(pb::AdbWifiRequest),
    /// `AppListRequest`.
    AppList,
}

/// Per-device bookkeeping that is not part of the public snapshot.
#[derive(Debug)]
pub(crate) struct DeviceRecord {
    pub device: Device,
    pub last_discovered: Option<Instant>,
    pub notifications: HashMap<String, Notification>,
    pub last_dial: Option<Instant>,
    pub backoff: Duration,
    pub next_dial: Option<Instant>,
    /// Set when somebody else answered at this device's address: no automatic
    /// dial (reconnect or discovery hint) before this time.
    pub misdial_until: Option<Instant>,
    /// Timed hold expiry (`Disconnect.hold_seconds > 0`); `None` while held means "until a user acts".
    pub hold_until: Option<Instant>,
    /// Reason of the current hold (`user`, `shutdown`, ...).
    pub hold_reason: String,
}

impl DeviceRecord {
    fn new(id: &str) -> Self {
        Self {
            device: Device::new(id),
            last_discovered: None,
            notifications: HashMap::new(),
            last_dial: None,
            backoff: Duration::from_secs(1),
            next_dial: None,
            misdial_until: None,
            hold_until: None,
            hold_reason: String::new(),
        }
    }

    /// Pause automatic dialling (ADR-0012). `hold_seconds == 0` holds until a user acts.
    pub fn hold(&mut self, hold_seconds: u32, reason: &str) {
        self.device.held = true;
        self.hold_until = (hold_seconds > 0)
            .then(|| Instant::now() + Duration::from_secs(u64::from(hold_seconds)));
        self.hold_reason = reason.to_string();
        self.next_dial = None;
    }

    /// Lift the hold. Returns whether the device was held.
    pub fn release_hold(&mut self) -> bool {
        let was = self.device.held;
        self.device.held = false;
        self.hold_until = None;
        self.hold_reason.clear();
        was
    }

    /// Whether the hold has expired on its own.
    pub fn hold_expired(&self, now: Instant) -> bool {
        self.device.held && self.hold_until.is_some_and(|t| t <= now)
    }

    /// Insert an address at the front, deduplicated and capped.
    pub fn remember_addr(&mut self, addr: SocketAddr) {
        self.device.addrs.retain(|a| *a != addr);
        self.device.addrs.insert(0, addr);
        self.device.addrs.truncate(MAX_ADDRS);
    }
}

/// Owns all [`Device`]s and the broadcast event bus.
#[derive(Debug)]
pub struct DeviceManager {
    devices: HashMap<String, DeviceRecord>,
    events: broadcast::Sender<Event>,
}

impl DeviceManager {
    /// Create with an event bus of the given capacity.
    pub fn new(capacity: usize) -> Self {
        let (events, _) = broadcast::channel(capacity);
        Self {
            devices: HashMap::new(),
            events,
        }
    }

    /// Subscribe to events.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Publish an event (receivers that lag simply miss it).
    pub fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// Snapshot of one device.
    pub fn get(&self, id: &str) -> Option<Device> {
        self.devices.get(id).map(|r| r.device.clone())
    }

    /// Snapshots of all devices.
    pub fn list(&self) -> Vec<Device> {
        self.devices.values().map(|r| r.device.clone()).collect()
    }

    /// Ids of all devices.
    pub fn ids(&self) -> Vec<String> {
        self.devices.keys().cloned().collect()
    }

    pub(crate) fn record(&self, id: &str) -> Option<&DeviceRecord> {
        self.devices.get(id)
    }

    pub(crate) fn record_mut(&mut self, id: &str) -> Option<&mut DeviceRecord> {
        self.devices.get_mut(id)
    }

    pub(crate) fn records_mut(&mut self) -> impl Iterator<Item = &mut DeviceRecord> {
        self.devices.values_mut()
    }

    /// Get or create a record, emitting `DeviceAdded` on creation.
    pub(crate) fn ensure(&mut self, id: &str) -> &mut DeviceRecord {
        if !self.devices.contains_key(id) {
            self.devices.insert(id.to_string(), DeviceRecord::new(id));
            self.emit(Event::DeviceAdded(id.to_string()));
        }
        self.devices.get_mut(id).expect("record was just inserted")
    }

    /// Remove a record, emitting `DeviceRemoved`.
    pub(crate) fn remove(&mut self, id: &str) -> bool {
        if self.devices.remove(id).is_some() {
            self.emit(Event::DeviceRemoved(id.to_string()));
            true
        } else {
            false
        }
    }

    /// Emit `DeviceChanged` for `id`.
    pub(crate) fn changed(&self, id: &str) {
        self.emit(Event::DeviceChanged(id.to_string()));
    }
}
