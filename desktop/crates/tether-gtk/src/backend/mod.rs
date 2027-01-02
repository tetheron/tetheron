// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend abstraction between the UI and the `tetherd` daemon.
//!
//! The UI only ever talks to a [`Backend`] trait object. The real
//! implementation ([`dbus::DbusBackend`]) speaks the session D-Bus API
//! documented in `docs/reference/dbus-api.md`; the optional [`mock::MockBackend`]
//! (cargo feature `mock`) fakes the same surface in-process so the UI can be
//! developed without a running daemon.
//!
//! State changes are pushed to the UI as [`BackendEvent`]s over an
//! `async_channel`; the UI consumes them on the GTK main context.
//!
//! Every type below is the typed form of a D-Bus property, method argument,
//! return value or signal from `docs/reference/dbus-api.md`, Milestone 1 and the
//! "Milestone 2 additions" and "Milestone 3 additions (calls)" sections
//! (the call types live in [`calls`]) and "Milestone 4 additions (enhanced
//! tier)" (types in [`enhance`], [`apps`] and [`webcam`]). Field names follow
//! the dict keys.

use std::collections::BTreeMap;
use std::fmt;
use std::os::fd::OwnedFd;

use async_trait::async_trait;

use crate::i18n::{gettext, gettext_f, ngettext_f, pgettext};

pub use calls::{
    AudioTarget, BtPairingStage, BtState, Call, CallAudio, CallCaps, CallDirection, CallLogEntry,
    CallLogType, CallRoute, CallStatus,
};

pub use apps::{AppInfo, PhoneAudioState};
pub use enhance::{
    AdbPairingStage, AdbState, AdbTransport, EnhancedCaps, EnhancedState, GrantItem, MirrorConfig,
    MirrorInfo, MirrorOptions,
};
pub use save_media::{SaveMediaItem, SaveMediaProgress, SaveMediaResult};
pub use webcam::{
    CameraInfo, WebcamConfig, WebcamInfo, WebcamSettings, WebcamSetup, WebcamSetupAction,
    WebcamSetupState, WebcamState,
};

pub mod apps;
pub mod calls;
pub mod dbus;
pub mod enhance;
#[cfg(feature = "mock")]
pub mod mock;
#[cfg(feature = "mock")]
mod mock_data;
pub mod pairing;
pub mod save_media;
pub mod webcam;

/// Result type used by every backend operation.
pub type Result<T> = std::result::Result<T, BackendError>;

/// Error returned by backend operations.
#[derive(Debug)]
pub enum BackendError {
    /// The daemon is not on the bus (not running and not activatable).
    Unavailable,
    /// The daemon returned an error for this call.
    Daemon(String),
    /// Transport / bus level failure.
    Bus(String),
    /// The device the UI referred to is no longer known.
    UnknownDevice,
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str(&gettext("Tetheron service is not running")),
            Self::Daemon(message) => f.write_str(message),
            // Translators: {error} is a technical error message from D-Bus,
            // the system the app uses to talk to the Tetheron service.
            Self::Bus(error) => {
                f.write_str(&gettext_f("D-Bus error: {error}", &[("error", error)]))
            }
            // Translators: an error message: the phone or computer an action
            // was meant for is not known (any more).
            Self::UnknownDevice => f.write_str(&gettext("unknown device")),
        }
    }
}

impl std::error::Error for BackendError {}

/// `Kind` property of `org.tether.Device1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeviceKind {
    Desktop,
    Phone,
    Tablet,
    #[default]
    Unknown,
}

impl DeviceKind {
    pub fn parse(s: &str) -> Self {
        match s {
            "desktop" => Self::Desktop,
            "phone" => Self::Phone,
            "tablet" => Self::Tablet,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Phone => "phone",
            Self::Tablet => "tablet",
            Self::Unknown => "unknown",
        }
    }

    /// Symbolic icon name for this kind.
    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Desktop => "computer-symbolic",
            Self::Phone => "phone-symbolic",
            Self::Tablet => "tablet-symbolic",
            Self::Unknown => "network-wireless-symbolic",
        }
    }
}

/// `PairState` property of `org.tether.Device1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PairState {
    #[default]
    None,
    RequestedByUs,
    RequestedByPeer,
    Confirming,
    Paired,
}

impl PairState {
    pub fn parse(s: &str) -> Self {
        match s {
            "requested_by_us" => Self::RequestedByUs,
            "requested_by_peer" => Self::RequestedByPeer,
            "confirming" => Self::Confirming,
            "paired" => Self::Paired,
            _ => Self::None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::RequestedByUs => "requested_by_us",
            Self::RequestedByPeer => "requested_by_peer",
            Self::Confirming => "confirming",
            Self::Paired => "paired",
        }
    }

    /// A pairing handshake is in flight (SAS may be visible).
    pub fn in_progress(self) -> bool {
        matches!(
            self,
            Self::RequestedByUs | Self::RequestedByPeer | Self::Confirming
        )
    }
}

/// `DndFilter` property: Android interruption filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DndFilter {
    /// DND off: everything interrupts.
    All,
    /// Priority only.
    Priority,
    /// Alarms only.
    Alarms,
    /// Total silence.
    None,
    #[default]
    Unknown,
}

impl DndFilter {
    pub fn parse(s: &str) -> Self {
        match s {
            "all" => Self::All,
            "priority" => Self::Priority,
            "alarms" => Self::Alarms,
            "none" => Self::None,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Priority => "priority",
            Self::Alarms => "alarms",
            Self::None => "none",
            Self::Unknown => "unknown",
        }
    }

    /// Human label for the mode.
    pub fn label(self) -> String {
        match self {
            // Translators: these five are states of "Do not disturb" on the
            // phone.
            Self::All => pgettext("do not disturb", "Off"),
            Self::Priority => gettext("Priority only"),
            Self::Alarms => gettext("Alarms only"),
            Self::None => gettext("Total silence"),
            Self::Unknown => pgettext("do not disturb", "Unknown"),
        }
    }

    /// Do-not-disturb is engaged in some form.
    pub fn is_on(self) -> bool {
        matches!(self, Self::Priority | Self::Alarms | Self::None)
    }
}

/// `ClipboardSync` daemon property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipboardSyncMode {
    Off,
    ToPhone,
    FromPhone,
    #[default]
    Both,
}

impl ClipboardSyncMode {
    pub const ALL: [Self; 4] = [Self::Off, Self::ToPhone, Self::FromPhone, Self::Both];

    pub fn parse(s: &str) -> Self {
        match s {
            "off" => Self::Off,
            "to_phone" => Self::ToPhone,
            "from_phone" => Self::FromPhone,
            _ => Self::Both,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::ToPhone => "to_phone",
            Self::FromPhone => "from_phone",
            Self::Both => "both",
        }
    }

    pub fn label(self) -> String {
        match self {
            // Translators: these four say in which direction the clipboard
            // is shared between computer and phone.
            Self::Off => pgettext("clipboard sync", "Off"),
            Self::ToPhone => gettext("Desktop to phone"),
            Self::FromPhone => gettext("Phone to desktop"),
            Self::Both => gettext("Both directions"),
        }
    }

    /// Desktop clipboard changes may be pushed to the phone.
    pub fn allows_to_phone(self) -> bool {
        matches!(self, Self::ToPhone | Self::Both)
    }

    /// Phone clipboard texts may be applied to the desktop clipboard.
    pub fn allows_from_phone(self) -> bool {
        matches!(self, Self::FromPhone | Self::Both)
    }
}

/// One entry of the `Sims` property: `(sub_id, carrier, network_type, level_0_4, data_active)`.
/// A daemon may append `display_name s` and `slot i` to the struct; both are
/// read when present.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SimInfo {
    pub sub_id: i32,
    pub carrier: String,
    pub network_type: String,
    /// Signal level 0..=4.
    pub level: u32,
    pub data_active: bool,
    /// The name the user gave this SIM on the phone ("Work"), or `""` when
    /// the daemon does not report it.
    pub display_name: String,
    /// Physical slot, counted from 0, when the daemon reports it.
    pub slot: Option<u32>,
}

/// Snapshot of every property of a `org.tether.Device1` object.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceSnapshot {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub paired: bool,
    pub connected: bool,
    pub reachable: bool,
    pub addresses: Vec<String>,
    pub pair_state: PairState,
    pub pairing_sas: String,
    /// 0..=100, `-1` unknown.
    pub battery_level: i32,
    pub battery_charging: bool,
    pub model: String,
    pub manufacturer: String,
    pub os_version: String,
    pub capabilities: Vec<String>,
    /// Milliseconds since the Unix epoch.
    pub last_seen: u64,
    /// Auto-reconnect paused after a Disconnect (ADR-0012); `Connect()` clears it.
    pub held: bool,
    pub dnd_filter: DndFilter,
    pub dnd_can_change: bool,
    pub sims: Vec<SimInfo>,
    /// `""` when not on Wi-Fi.
    pub wifi_ssid: String,
    /// 0..=4, `-1` unknown.
    pub wifi_level: i32,
    pub airplane_mode: bool,
    /// Find-my-phone in progress.
    pub ringing: bool,
    /// Last text received from the phone's clipboard.
    pub last_clipboard: String,
    // --- Milestone 3: calls ---
    /// Current calls; empty when idle.
    pub calls: Vec<Call>,
    /// Phone can answer/reject/hang up.
    pub can_control_calls: bool,
    /// Phone can place calls.
    pub can_dial: bool,
    /// The phone's BlueZ address if known.
    pub bt_address: String,
    pub bt_state: BtState,
    /// Where call audio currently plays.
    pub call_audio: CallAudio,
    /// Unseen missed calls (desktop-local).
    pub missed_calls: u32,
    // --- Milestone 4: enhanced tier ---
    pub enhanced_state: EnhancedState,
    /// Human-readable reason for `error`, `unauthorized`, `debugging_off`.
    pub enhanced_detail: String,
    /// `ShellHello.abilities` while `ready`.
    pub enhanced_abilities: Vec<String>,
    /// Linked adb serial, empty if none.
    pub adb_serial: String,
    pub adb_transport: AdbTransport,
    /// The app can switch Wireless debugging on.
    pub can_rearm_adb: bool,
    /// Running mirrors.
    pub mirrors: Vec<MirrorInfo>,
    // --- Milestone 4.2: phone audio ---
    /// The user wants the phone's audio on this PC.
    pub phone_audio: bool,
    pub phone_audio_state: PhoneAudioState,
    /// Reason for `error`/`unsupported`; the source while `playing`.
    pub phone_audio_detail: String,
    // --- Milestone 4.3: phone as webcam ---
    /// The user wants this phone's camera as the PC's webcam.
    pub webcam: bool,
    pub webcam_state: WebcamState,
    /// Reason for `error`/`unsupported`, or why nothing is streaming yet.
    pub webcam_detail: String,
    /// What is streaming (while `streaming`).
    pub webcam_info: WebcamInfo,
    /// The phone's cameras (cached by the daemon).
    pub cameras: Vec<CameraInfo>,
    pub webcam_settings: WebcamSettings,
}

impl DeviceSnapshot {
    /// Does the peer advertise `cap` in its `Hello.capabilities`?
    pub fn has_capability(&self, cap: &str) -> bool {
        self.capabilities.iter().any(|c| c == cap)
    }
}

/// One entry of the `actions` array of a notification: `(index, title, remote_input, placeholder)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationAction {
    pub index: u32,
    pub title: String,
    pub remote_input: bool,
    pub placeholder: String,
}

/// One entry of the `messages` array: `(sender, text, ts_ms, from_self)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationMessage {
    pub sender: String,
    pub text: String,
    pub ts_ms: u64,
    pub from_self: bool,
}

/// Typed form of the `a{sv}` notification dict from `docs/reference/dbus-api.md`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Notification {
    pub key: String,
    pub package: String,
    pub app_name: String,
    pub title: String,
    pub text: String,
    pub big_text: String,
    pub sub_text: String,
    pub when_ms: u64,
    pub category: String,
    pub ongoing: bool,
    pub clearable: bool,
    pub silent: bool,
    pub conversation: bool,
    pub conversation_title: String,
    pub icon_path: String,
    pub app_icon_path: String,
    pub has_content_intent: bool,
    pub actions: Vec<NotificationAction>,
    pub messages: Vec<NotificationMessage>,
}

impl Notification {
    /// The first action that takes remote input, if any (used for the inline reply row).
    pub fn reply_action(&self) -> Option<&NotificationAction> {
        self.actions.iter().find(|a| a.remote_input)
    }
}

/// Properties of `org.tether.Daemon1`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DaemonInfo {
    pub self_id: String,
    pub self_name: String,
    pub version: String,
    pub discoverable: bool,
    pub show_desktop_notifications: bool,
    /// Where received files land.
    pub download_dir: String,
    /// Accept `FileOffer`s from paired devices without asking.
    pub auto_accept_files: bool,
    pub clipboard_sync: ClipboardSyncMode,
    /// Desktop notification for new incoming messages.
    pub message_notifications: bool,
    /// `GroupNotificationsByApp`: the daemon's desktop pop-ups of one phone
    /// app replace each other instead of piling up (default true).
    pub group_notifications_by_app: bool,
    /// `FileManagerEntries`: the daemon keeps a "Send to <phone> using
    /// Tetheron" entry in the file manager's menu (default true).
    pub file_manager_entries: bool,
    /// `DndSync`: a change of do not disturb on the desktop is copied to the
    /// phones and a change on a phone to the desktop (default false).
    pub dnd_sync: bool,
    /// `DndSyncDesktop`: the desktop whose do-not-disturb switch the sync
    /// uses (`gnome`, `cinnamon`, `plasma`, `xfce`), empty when the daemon
    /// knows none for the running desktop.
    pub dnd_sync_desktop: String,
    /// `UpdateCheck`: the daemon asks GitHub once a day whether a newer
    /// Tetheron exists (default true; false on a daemon without the check).
    pub update_check: bool,
    /// `UpdateAvailable`: the newer version (`0.7.0`), empty when there is
    /// none or the check is off.
    pub update_available: String,
    /// `UpdateUrl`: the release page of `update_available`, else empty.
    pub update_url: String,
    /// `InstallKind`: `appimage`, `deb`, `tarball` or `other`; empty on a
    /// daemon without the check.
    pub install_kind: String,
    /// Route call audio to the PC automatically on answer.
    pub call_audio_on_pc: bool,
    /// Play a ringtone on the PC for incoming calls.
    pub call_ringtone: bool,
    /// Pause desktop MPRIS players while ringing/in call.
    pub pause_media_on_call: bool,
    /// Is a usable adb installed (Milestone 4)?
    pub adb_state: AdbState,
    /// e.g. `34.0.4`, empty when missing.
    pub adb_version: String,
    /// The machine's virtual camera device (Milestone 4.3).
    pub webcam: WebcamSetup,
}

// ---------------------------------------------------------------------------
// Messages and contacts
// ---------------------------------------------------------------------------

/// Conversation dict (`GetConversations`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Conversation {
    pub thread_id: String,
    pub addresses: Vec<String>,
    /// Contact names joined, falls back to numbers.
    pub display_name: String,
    pub snippet: String,
    pub date_ms: u64,
    /// Desktop-local (ADR-0011).
    pub unread_count: u32,
    pub message_count: u32,
    pub archived: bool,
    /// First contact's photo or `""`.
    pub photo_path: String,
    /// The SIM (`sub_id`) a reply goes out on by default; `None` when the
    /// phone uses its default (the dict's `sub_id` is negative or missing).
    pub reply_sim: Option<i32>,
}

impl Conversation {
    /// More than one address → group MMS thread.
    pub fn is_group(&self) -> bool {
        self.addresses.len() > 1
    }

    /// Display name or the joined addresses.
    pub fn title(&self) -> String {
        if self.display_name.is_empty() {
            self.addresses.join(", ")
        } else {
            self.display_name.clone()
        }
    }
}

/// `type` field of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MessageType {
    #[default]
    Inbox,
    Sent,
    Draft,
    Outbox,
    Failed,
    Queued,
}

impl MessageType {
    pub fn parse(s: &str) -> Self {
        match s {
            "sent" => Self::Sent,
            "draft" => Self::Draft,
            "outbox" => Self::Outbox,
            "failed" => Self::Failed,
            "queued" => Self::Queued,
            _ => Self::Inbox,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Sent => "sent",
            Self::Draft => "draft",
            Self::Outbox => "outbox",
            Self::Failed => "failed",
            Self::Queued => "queued",
        }
    }

    /// Written by this side (shown on the right).
    pub fn is_outgoing(self) -> bool {
        !matches!(self, Self::Inbox)
    }
}

/// One entry of a message's `attachments` array.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attachment {
    pub part_id: String,
    pub mime: String,
    pub size: u64,
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Cached file or `""` (request it with `RequestAttachment`).
    pub path: String,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }

    pub fn is_video(&self) -> bool {
        self.mime.starts_with("video/")
    }
}

/// Message dict (`GetMessages`, `MessageAdded`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Message {
    pub id: String,
    pub thread_id: String,
    pub addresses: Vec<String>,
    pub body: String,
    pub date_ms: u64,
    pub kind: MessageType,
    /// Desktop-local read state.
    pub read: bool,
    pub sub_id: i32,
    pub mms: bool,
    pub subject: String,
    pub attachments: Vec<Attachment>,
    /// Resolved contact or `""`.
    pub sender_name: String,
    /// Sent from this desktop, no `MessageSendResult` yet.
    pub pending: bool,
}

/// Contact dict (`GetContacts`, `LookupContact`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Contact {
    pub uid: String,
    pub display_name: String,
    /// `(type, number)`.
    pub phones: Vec<(String, String)>,
    /// `(type, address)`.
    pub emails: Vec<(String, String)>,
    pub photo_path: String,
    pub starred: bool,
}

// ---------------------------------------------------------------------------
// Media, volume
// ---------------------------------------------------------------------------

/// Media session dict (`GetMediaSessions`, `MediaSessionsChanged`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaSession {
    pub id: String,
    pub package: String,
    pub app_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_path: String,
    pub playing: bool,
    pub position_ms: u64,
    /// When `position_ms` was sampled.
    pub position_ts_ms: u64,
    pub duration_ms: u64,
    pub can_seek: bool,
    pub can_next: bool,
    pub can_prev: bool,
    pub can_pause: bool,
    pub can_play: bool,
    pub playback_speed: f64,
}

impl MediaSession {
    /// Position extrapolated to `now_ms` while playing.
    pub fn position_at(&self, now_ms: u64) -> u64 {
        if !self.playing || self.position_ts_ms == 0 {
            return self.position_ms.min(self.duration_ms.max(self.position_ms));
        }
        let speed = if self.playback_speed > 0.0 {
            self.playback_speed
        } else {
            1.0
        };
        let elapsed = now_ms.saturating_sub(self.position_ts_ms) as f64 * speed;
        let pos = self.position_ms + elapsed as u64;
        if self.duration_ms > 0 {
            pos.min(self.duration_ms)
        } else {
            pos
        }
    }
}

/// `action` argument of `MediaCommand`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
    Stop,
    Seek,
}

impl MediaAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Toggle => "toggle",
            Self::Next => "next",
            Self::Prev => "prev",
            Self::Stop => "stop",
            Self::Seek => "seek",
        }
    }
}

/// One entry of `GetVolumes`: `(stream, level, max, muted)`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Volume {
    /// `music|ring|call|notification|alarm`.
    pub stream: String,
    pub level: u32,
    pub max: u32,
    pub muted: bool,
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

/// `direction` of a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransferDirection {
    #[default]
    In,
    Out,
}

impl TransferDirection {
    pub fn parse(s: &str) -> Self {
        if s == "out" {
            Self::Out
        } else {
            Self::In
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Out => "out",
        }
    }
}

/// `state` of a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransferState {
    #[default]
    Offered,
    Accepted,
    Running,
    Done,
    Failed,
    Cancelled,
    Rejected,
}

impl TransferState {
    pub fn parse(s: &str) -> Self {
        match s {
            "accepted" => Self::Accepted,
            "running" => Self::Running,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "rejected" => Self::Rejected,
            _ => Self::Offered,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Offered => "offered",
            Self::Accepted => "accepted",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Rejected => "rejected",
        }
    }

    pub fn label(self) -> String {
        match self {
            // Translators: these seven are states of a file transfer.
            Self::Offered => gettext("Waiting for the other side"),
            Self::Accepted => pgettext("file transfer", "Starting"),
            Self::Running => pgettext("file transfer", "Transferring"),
            Self::Done => pgettext("file transfer", "Done"),
            Self::Failed => pgettext("file transfer", "Failed"),
            Self::Cancelled => pgettext("file transfer", "Cancelled"),
            Self::Rejected => pgettext("file transfer", "Declined"),
        }
    }

    /// Still in flight (can be cancelled).
    pub fn is_active(self) -> bool {
        matches!(self, Self::Offered | Self::Accepted | Self::Running)
    }
}

/// One entry of a transfer's `files` array.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TransferFile {
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub bytes_done: u64,
    /// Local path once known (received files, or the source for outgoing).
    pub path: String,
    pub state: String,
}

/// Transfer dict (`GetTransfers`, `TransferUpdated`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Transfer {
    pub transfer_id: String,
    pub direction: TransferDirection,
    pub files: Vec<TransferFile>,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub state: TransferState,
    pub error: String,
    pub started_ms: u64,
}

impl Transfer {
    /// Completion ratio 0.0..=1.0.
    pub fn fraction(&self) -> f64 {
        if self.bytes_total == 0 {
            if self.state == TransferState::Done {
                1.0
            } else {
                0.0
            }
        } else {
            (self.bytes_done as f64 / self.bytes_total as f64).clamp(0.0, 1.0)
        }
    }

    /// "photo.jpg" or "3 files".
    pub fn title(&self) -> String {
        match self.files.len() {
            // Translators: title of a file transfer whose files are not
            // known (noun).
            0 => gettext("Transfer"),
            1 => self.files[0].name.clone(),
            // Translators: title of a file transfer of several files.
            n => ngettext_f("{n} file", "{n} files", n as u64, &[("n", &n)]),
        }
    }
}

/// One `(name, size, mime)` of a `FileOffered` signal.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OfferedFile {
    pub name: String,
    pub size: u64,
    pub mime: String,
}

// ---------------------------------------------------------------------------
// Photos
// ---------------------------------------------------------------------------

/// `kind` argument of `GetMediaItems`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaKind {
    #[default]
    All,
    Image,
    Video,
    Screenshot,
}

impl MediaKind {
    pub const ALL: [Self; 4] = [Self::All, Self::Image, Self::Video, Self::Screenshot];

    pub fn parse(s: &str) -> Self {
        match s {
            "image" => Self::Image,
            "video" => Self::Video,
            "screenshot" => Self::Screenshot,
            _ => Self::All,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Image => "image",
            Self::Video => "video",
            Self::Screenshot => "screenshot",
        }
    }

    pub fn label(self) -> String {
        match self {
            // Translators: these four are filters of the phone's photos:
            // everything, photos, videos, screenshots.
            Self::All => pgettext("photos filter", "All"),
            Self::Image => gettext("Photos"),
            Self::Video => gettext("Videos"),
            Self::Screenshot => gettext("Screenshots"),
        }
    }
}

/// Media item dict (`GetMediaItems`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaItem {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub date_ms: u64,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub album: String,
    /// `image|video|screenshot`.
    pub kind: String,
    pub orientation: u32,
    /// Cached thumbnail or `""` (request it with `RequestThumbnail`).
    pub thumb_path: String,
}

impl MediaItem {
    pub fn is_video(&self) -> bool {
        self.kind == "video" || self.mime.starts_with("video/")
    }
}

/// Return value of `GetMediaItems`: one page plus the `more` flag.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaPage {
    pub items: Vec<MediaItem>,
    pub more: bool,
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

/// Everything the UI needs to know about, pushed asynchronously by the backend.
#[derive(Debug, Clone)]
pub enum BackendEvent {
    /// The daemon appeared (or was reachable at startup). Carries its properties
    /// and the full current device list; the UI should rebuild its model.
    DaemonAvailable {
        info: DaemonInfo,
        devices: Vec<DeviceSnapshot>,
    },
    /// The daemon left the bus.
    DaemonUnavailable,
    /// One or more `org.tether.Daemon1` properties changed.
    DaemonChanged(DaemonInfo),
    DeviceAdded(DeviceSnapshot),
    DeviceRemoved(String),
    /// Any property of a device changed; a full fresh snapshot is sent.
    DeviceChanged(DeviceSnapshot),
    NotificationPosted {
        device_id: String,
        notification: Notification,
    },
    NotificationRemoved {
        device_id: String,
        key: String,
    },
    /// User clicked "Reply" on a desktop notification: focus the reply box for `key`.
    ReplyRequested {
        device_id: String,
        key: String,
    },
    PairingFinished {
        device_id: String,
        success: bool,
        reason: String,
    },
    /// A phone connected using the current pairing QR.
    QrPairingStarted {
        device_id: String,
    },
    /// `Daemon1.FileOffered`: a paired device offers files and `AutoAcceptFiles` is off.
    FileOffered {
        device_id: String,
        transfer_id: String,
        files: Vec<OfferedFile>,
    },
    /// Thread list order/snippets changed; re-fetch conversations.
    ConversationsChanged {
        device_id: String,
    },
    /// New or updated message (incoming or sent).
    MessageAdded {
        device_id: String,
        message: Message,
    },
    MessageRemoved {
        device_id: String,
        message_id: String,
    },
    MessageSendResult {
        device_id: String,
        request_id: String,
        ok: bool,
        error: String,
        message_id: String,
    },
    /// `path` empty on failure.
    AttachmentReady {
        device_id: String,
        part_id: String,
        path: String,
    },
    ContactsChanged {
        device_id: String,
    },
    MediaSessionsChanged {
        device_id: String,
        sessions: Vec<MediaSession>,
    },
    VolumesChanged {
        device_id: String,
        volumes: Vec<Volume>,
    },
    /// The phone pushed its clipboard (ADR-0013).
    ClipboardReceived {
        device_id: String,
        text: String,
    },
    ShareReceived {
        device_id: String,
        text: String,
        url: String,
        open: bool,
    },
    TransferUpdated {
        device_id: String,
        transfer: Transfer,
    },
    /// One completed incoming file.
    FileReceived {
        device_id: String,
        path: String,
    },
    /// Photo index refreshed; re-query.
    MediaItemsChanged {
        device_id: String,
    },
    ThumbnailReady {
        device_id: String,
        id: String,
        path: String,
    },
    /// `path` empty on failure.
    MediaFetched {
        device_id: String,
        request_id: String,
        id: String,
        path: String,
    },
    MediaDeleted {
        device_id: String,
        request_id: String,
        deleted: Vec<String>,
        failed: Vec<String>,
        needs_confirmation: bool,
    },
    /// Why the `MediaFetched` with an empty path that follows has none.
    MediaFetchFailed {
        device_id: String,
        request_id: String,
        id: String,
        error: String,
    },
    /// A [`Backend::save_media`] job finished one more item.
    SaveMediaProgress {
        device_id: String,
        progress: SaveMediaProgress,
    },
    /// A [`Backend::save_media`] job ended (done or cancelled).
    SaveMediaFinished {
        device_id: String,
        result: SaveMediaResult,
    },
    /// The user clicked "Reply" on a desktop notification for a *message*: open
    /// the thread and focus the composer.
    MessageReplyRequested {
        device_id: String,
        thread_id: String,
    },
    /// `CallStateChanged`: the full current call list.
    CallStateChanged {
        device_id: String,
        calls: Vec<Call>,
    },
    CallCommandFailed {
        device_id: String,
        request_id: String,
        error: String,
    },
    /// Emitted once per ringing call: show the banner.
    IncomingCall {
        device_id: String,
        call: Call,
    },
    /// Call log changed on the phone; re-query the newest page.
    CallLogChanged {
        device_id: String,
    },
    /// Guided Bluetooth pairing progress; at `confirm` the detail is the passkey.
    BluetoothPairing {
        device_id: String,
        stage: BtPairingStage,
        detail: String,
    },
    /// The user picked "Call back" (or similar) on one of the daemon's call
    /// notifications: open the dialer with this number. Not in the documented
    /// API; produced from `ReplyRequested("call:<number>")` (see dbus.rs).
    CallBackRequested {
        device_id: String,
        number: String,
    },
    /// `Daemon1.AdbPairingChanged`: Wireless debugging pairing progress; at
    /// `failed` the detail is the reason.
    AdbPairingChanged {
        stage: AdbPairingStage,
        detail: String,
    },
    /// `Device1.AppsChanged`: the app list or an icon path changed.
    AppsChanged {
        device_id: String,
    },
    /// `Device1.MirrorEnded`: a mirror ended on the phone side.
    MirrorEnded {
        device_id: String,
        mirror_id: String,
        reason: String,
    },
}

impl fmt::Display for BackendEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DaemonAvailable { devices, .. } => {
                write!(f, "DaemonAvailable({} devices)", devices.len())
            }
            Self::DaemonUnavailable => write!(f, "DaemonUnavailable"),
            Self::DaemonChanged(_) => write!(f, "DaemonChanged"),
            Self::DeviceAdded(d) => write!(f, "DeviceAdded({})", d.id),
            Self::DeviceRemoved(id) => write!(f, "DeviceRemoved({id})"),
            Self::DeviceChanged(d) => write!(f, "DeviceChanged({})", d.id),
            Self::NotificationPosted {
                device_id,
                notification,
            } => {
                write!(f, "NotificationPosted({device_id}, {})", notification.key)
            }
            Self::NotificationRemoved { device_id, key } => {
                write!(f, "NotificationRemoved({device_id}, {key})")
            }
            Self::ReplyRequested { device_id, key } => {
                write!(f, "ReplyRequested({device_id}, {key})")
            }
            Self::PairingFinished {
                device_id, success, ..
            } => {
                write!(f, "PairingFinished({device_id}, {success})")
            }
            Self::QrPairingStarted { device_id } => write!(f, "QrPairingStarted({device_id})"),
            Self::FileOffered {
                device_id,
                transfer_id,
                files,
            } => write!(
                f,
                "FileOffered({device_id}, {transfer_id}, {} files)",
                files.len()
            ),
            Self::ConversationsChanged { device_id } => {
                write!(f, "ConversationsChanged({device_id})")
            }
            Self::MessageAdded { device_id, message } => {
                write!(f, "MessageAdded({device_id}, {})", message.id)
            }
            Self::MessageRemoved {
                device_id,
                message_id,
            } => write!(f, "MessageRemoved({device_id}, {message_id})"),
            Self::MessageSendResult {
                device_id,
                request_id,
                ok,
                ..
            } => write!(f, "MessageSendResult({device_id}, {request_id}, {ok})"),
            Self::AttachmentReady {
                device_id, part_id, ..
            } => write!(f, "AttachmentReady({device_id}, {part_id})"),
            Self::ContactsChanged { device_id } => write!(f, "ContactsChanged({device_id})"),
            Self::MediaSessionsChanged {
                device_id,
                sessions,
            } => write!(f, "MediaSessionsChanged({device_id}, {})", sessions.len()),
            Self::VolumesChanged { device_id, .. } => write!(f, "VolumesChanged({device_id})"),
            Self::ClipboardReceived { device_id, text } => {
                write!(f, "ClipboardReceived({device_id}, {} chars)", text.len())
            }
            Self::ShareReceived { device_id, .. } => write!(f, "ShareReceived({device_id})"),
            Self::TransferUpdated {
                device_id,
                transfer,
            } => write!(
                f,
                "TransferUpdated({device_id}, {}, {})",
                transfer.transfer_id,
                transfer.state.as_str()
            ),
            Self::FileReceived { device_id, path } => {
                write!(f, "FileReceived({device_id}, {path})")
            }
            Self::MediaItemsChanged { device_id } => write!(f, "MediaItemsChanged({device_id})"),
            Self::ThumbnailReady { device_id, id, .. } => {
                write!(f, "ThumbnailReady({device_id}, {id})")
            }
            Self::MediaFetched {
                device_id,
                request_id,
                id,
                ..
            } => write!(f, "MediaFetched({device_id}, {request_id}, {id})"),
            Self::MediaDeleted {
                device_id,
                request_id,
                deleted,
                failed,
                needs_confirmation,
            } => write!(
                f,
                "MediaDeleted({device_id}, {request_id}, {} ok, {} failed, confirm={needs_confirmation})",
                deleted.len(),
                failed.len()
            ),
            Self::MediaFetchFailed {
                device_id,
                id,
                error,
                ..
            } => write!(f, "MediaFetchFailed({device_id}, {id}, {error})"),
            Self::SaveMediaProgress {
                device_id,
                progress,
            } => write!(
                f,
                "SaveMediaProgress({device_id}, {}, {}/{})",
                progress.job_id,
                progress.done(),
                progress.total
            ),
            Self::SaveMediaFinished { device_id, result } => write!(
                f,
                "SaveMediaFinished({device_id}, {}, {} saved, {} failed, cancelled={})",
                result.job_id,
                result.saved.len(),
                result.failed.len(),
                result.cancelled
            ),
            Self::MessageReplyRequested {
                device_id,
                thread_id,
            } => write!(f, "MessageReplyRequested({device_id}, {thread_id})"),
            Self::CallStateChanged { device_id, calls } => {
                write!(f, "CallStateChanged({device_id}, {} calls)", calls.len())
            }
            Self::CallCommandFailed {
                device_id,
                request_id,
                error,
            } => write!(f, "CallCommandFailed({device_id}, {request_id}, {error})"),
            Self::IncomingCall { device_id, call } => {
                write!(f, "IncomingCall({device_id}, {})", call.id)
            }
            Self::CallLogChanged { device_id } => write!(f, "CallLogChanged({device_id})"),
            Self::BluetoothPairing {
                device_id, stage, ..
            } => write!(f, "BluetoothPairing({device_id}, {})", stage.as_str()),
            Self::CallBackRequested { device_id, .. } => {
                write!(f, "CallBackRequested({device_id})")
            }
            Self::AppsChanged { device_id } => write!(f, "AppsChanged({device_id})"),
            Self::AdbPairingChanged { stage, .. } => {
                write!(f, "AdbPairingChanged({})", stage.as_str())
            }
            Self::MirrorEnded {
                device_id,
                mirror_id,
                reason,
            } => write!(f, "MirrorEnded({device_id}, {mirror_id}, {reason})"),
        }
    }
}

/// Sender half handed to a backend implementation.
pub type EventSender = async_channel::Sender<BackendEvent>;
/// Receiver half owned by the UI.
pub type EventReceiver = async_channel::Receiver<BackendEvent>;

/// The daemon surface the UI needs. Mirrors `docs/reference/dbus-api.md` one to one.
#[async_trait]
pub trait Backend: Send + Sync {
    /// Human readable name for logs ("D-Bus" / "mock").
    fn name(&self) -> &'static str;

    // --- org.tether.Daemon1 ------------------------------------------------

    async fn daemon_info(&self) -> Result<DaemonInfo>;
    async fn set_self_name(&self, name: &str) -> Result<()>;
    async fn set_discoverable(&self, discoverable: bool) -> Result<()>;
    async fn set_show_desktop_notifications(&self, show: bool) -> Result<()>;
    async fn set_download_dir(&self, dir: &str) -> Result<()>;
    async fn set_auto_accept_files(&self, auto: bool) -> Result<()>;
    async fn set_clipboard_sync(&self, mode: ClipboardSyncMode) -> Result<()>;
    async fn set_message_notifications(&self, enabled: bool) -> Result<()>;
    async fn set_group_notifications_by_app(&self, enabled: bool) -> Result<()>;
    async fn set_file_manager_entries(&self, enabled: bool) -> Result<()>;
    async fn set_dnd_sync(&self, enabled: bool) -> Result<()>;
    async fn set_update_check(&self, enabled: bool) -> Result<()>;
    /// `CheckForUpdates`: ask GitHub now. The newer version, or `""` when
    /// this one is the latest; an error when GitHub cannot be reached or the
    /// check is switched off.
    async fn check_for_updates(&self) -> Result<String>;
    async fn list_devices(&self) -> Result<Vec<DeviceSnapshot>>;
    async fn start_discovery(&self) -> Result<()>;
    async fn add_manual_address(&self, address: &str) -> Result<()>;
    async fn generate_pairing_qr(&self) -> Result<String>;
    async fn cancel_pairing_qr(&self) -> Result<()>;
    /// Answer a `FileOffered` signal.
    async fn accept_file_offer(
        &self,
        device_id: &str,
        transfer_id: &str,
        accept: bool,
    ) -> Result<()>;

    // --- org.tether.Device1: pairing, connection, notifications -------------

    async fn request_pair(&self, device_id: &str) -> Result<()>;
    async fn confirm_pair(&self, device_id: &str) -> Result<()>;
    async fn reject_pair(&self, device_id: &str) -> Result<()>;
    async fn unpair(&self, device_id: &str) -> Result<()>;
    async fn connect_device(&self, device_id: &str) -> Result<()>;
    async fn disconnect_device(&self, device_id: &str) -> Result<()>;
    async fn get_notifications(&self, device_id: &str) -> Result<Vec<Notification>>;
    /// `index = -1` opens the notification on the phone; `reply_text` is used for remote-input actions.
    async fn activate_notification(
        &self,
        device_id: &str,
        key: &str,
        index: i32,
        reply_text: &str,
    ) -> Result<()>;
    async fn dismiss_notification(&self, device_id: &str, key: &str) -> Result<()>;
    async fn get_app_notification_settings(
        &self,
        device_id: &str,
    ) -> Result<BTreeMap<String, bool>>;
    async fn set_app_notifications_enabled(
        &self,
        device_id: &str,
        package: &str,
        enabled: bool,
    ) -> Result<()>;

    // --- org.tether.Device1: messages -----------------------------------------

    /// Newest first; `limit = 0` = all.
    async fn get_conversations(
        &self,
        device_id: &str,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Conversation>>;
    /// Newest first; `before_ms = 0` = newest page.
    async fn get_messages(
        &self,
        device_id: &str,
        thread_id: &str,
        before_ms: u64,
        limit: u32,
    ) -> Result<Vec<Message>>;
    async fn get_message(&self, device_id: &str, message_id: &str) -> Result<Message>;
    /// Returns the request id; the outcome arrives as [`BackendEvent::MessageSendResult`].
    async fn send_message(
        &self,
        device_id: &str,
        addresses: &[String],
        body: &str,
        sub_id: i32,
        attachment_paths: &[String],
    ) -> Result<String>;
    async fn mark_thread_read(&self, device_id: &str, thread_id: &str) -> Result<()>;
    /// Cached path if present, else `""` and later [`BackendEvent::AttachmentReady`].
    async fn request_attachment(&self, device_id: &str, part_id: &str) -> Result<String>;
    async fn refresh_messages(&self, device_id: &str) -> Result<()>;
    async fn search_messages(
        &self,
        device_id: &str,
        query: &str,
        limit: u32,
    ) -> Result<Vec<Message>>;

    // --- org.tether.Device1: contacts -----------------------------------------

    async fn get_contacts(&self, device_id: &str) -> Result<Vec<Contact>>;
    /// `None` when the daemon returns an empty dict.
    async fn lookup_contact(&self, device_id: &str, address: &str) -> Result<Option<Contact>>;
    async fn refresh_contacts(&self, device_id: &str) -> Result<()>;

    // --- org.tether.Device1: media and volume ---------------------------------

    /// First entry is the active session.
    async fn get_media_sessions(&self, device_id: &str) -> Result<Vec<MediaSession>>;
    async fn media_command(
        &self,
        device_id: &str,
        session_id: &str,
        action: MediaAction,
        position_ms: u64,
    ) -> Result<()>;
    async fn get_volumes(&self, device_id: &str) -> Result<Vec<Volume>>;
    async fn set_volume(&self, device_id: &str, stream: &str, level: u32) -> Result<()>;

    // --- org.tether.Device1: status and controls ------------------------------

    async fn set_dnd(&self, device_id: &str, filter: DndFilter) -> Result<()>;
    async fn ring_phone(&self, device_id: &str, start: bool) -> Result<()>;
    async fn send_clipboard(&self, device_id: &str, text: &str) -> Result<()>;

    // --- org.tether.Device1: files --------------------------------------------

    /// Returns the transfer id.
    async fn send_files(&self, device_id: &str, paths: &[String]) -> Result<String>;
    async fn cancel_transfer(&self, device_id: &str, transfer_id: &str) -> Result<()>;
    /// Active and recently finished (last 20).
    async fn get_transfers(&self, device_id: &str) -> Result<Vec<Transfer>>;

    // --- org.tether.Device1: photos -------------------------------------------

    async fn get_media_items(
        &self,
        device_id: &str,
        kind: MediaKind,
        limit: u32,
        before_ms: u64,
        album: &str,
    ) -> Result<MediaPage>;
    /// Cached path or `""` + later [`BackendEvent::ThumbnailReady`].
    async fn request_thumbnail(&self, device_id: &str, id: &str, max_px: u32) -> Result<String>;
    /// Returns the request id; [`BackendEvent::MediaFetched`] carries the path.
    async fn fetch_media(&self, device_id: &str, id: &str) -> Result<String>;
    /// Returns the request id; [`BackendEvent::MediaDeleted`] reports the outcome.
    async fn delete_media(&self, device_id: &str, ids: &[String]) -> Result<String>;
    async fn get_albums(&self, device_id: &str) -> Result<Vec<String>>;
    /// Save the originals of `items` into `folder` (created if missing)
    /// without replacing any file. Returns the job id;
    /// [`BackendEvent::SaveMediaProgress`] follows after every item and
    /// [`BackendEvent::SaveMediaFinished`] once at the end.
    async fn save_media(
        &self,
        device_id: &str,
        items: &[SaveMediaItem],
        folder: &str,
    ) -> Result<String>;
    /// Stop a [`Backend::save_media`] job; its `SaveMediaFinished` follows.
    async fn cancel_save_media(&self, device_id: &str, job_id: &str) -> Result<()>;

    // --- org.tether.Device1: calls (M3) -----------------------------------------

    async fn answer_call(&self, device_id: &str, call_id: &str) -> Result<()>;
    async fn reject_call(&self, device_id: &str, call_id: &str) -> Result<()>;
    async fn hang_up_call(&self, device_id: &str, call_id: &str) -> Result<()>;
    async fn silence_call(&self, device_id: &str, call_id: &str) -> Result<()>;
    /// Returns the request id; failures arrive as [`BackendEvent::CallCommandFailed`].
    async fn dial(&self, device_id: &str, number: &str, sub_id: i32) -> Result<String>;
    async fn set_call_muted(&self, device_id: &str, call_id: &str, muted: bool) -> Result<()>;
    async fn set_call_audio(
        &self,
        device_id: &str,
        call_id: &str,
        target: AudioTarget,
    ) -> Result<()>;
    /// Newest first; `before_ms = 0` = newest page (inclusive, de-duplicate by id).
    async fn get_call_log(
        &self,
        device_id: &str,
        before_ms: u64,
        limit: u32,
    ) -> Result<Vec<CallLogEntry>>;
    async fn mark_calls_seen(&self, device_id: &str) -> Result<()>;
    async fn pair_bluetooth(&self, device_id: &str) -> Result<()>;
    async fn connect_bluetooth(&self, device_id: &str) -> Result<()>;
    async fn disconnect_bluetooth(&self, device_id: &str) -> Result<()>;

    // --- org.tether.Daemon1: call settings (M3) ----------------------------------

    async fn set_call_audio_on_pc(&self, enabled: bool) -> Result<()>;
    async fn set_call_ringtone(&self, enabled: bool) -> Result<()>;
    async fn set_pause_media_on_call(&self, enabled: bool) -> Result<()>;

    // --- org.tether.Daemon1: adb pairing (M4) -------------------------------------

    /// Begin Wireless debugging pairing. Returns `(qr_payload, service_name)`;
    /// progress arrives as [`BackendEvent::AdbPairingChanged`].
    async fn start_adb_pairing(&self) -> Result<(String, String)>;
    /// Fallback: pair with the 6-digit code the phone shows.
    async fn pair_adb_with_code(&self, code: &str) -> Result<()>;
    async fn cancel_adb_pairing(&self) -> Result<()>;

    // --- org.tether.Device1: enhanced tier (M4) -----------------------------------

    /// Link an adb device that is already connected and authorised (USB, or
    /// Wi-Fi after pairing) to this phone and start the helper.
    async fn set_up_enhanced(&self, device_id: &str) -> Result<()>;
    async fn restart_helper(&self, device_id: &str) -> Result<()>;
    /// Fails unless `CanRearmAdb`.
    async fn enable_wireless_debugging(&self, device_id: &str) -> Result<()>;
    /// Returns the mirror id and the mirror connection (`shell.proto` MIRROR
    /// framing; the first record is a `MirrorMeta`).
    async fn start_mirror(
        &self,
        device_id: &str,
        options: &MirrorOptions,
    ) -> Result<(String, OwnedFd)>;
    async fn configure_mirror(
        &self,
        device_id: &str,
        mirror_id: &str,
        config: MirrorConfig,
    ) -> Result<()>;
    /// Closing the connection has the same effect.
    async fn stop_mirror(&self, device_id: &str, mirror_id: &str) -> Result<()>;
    async fn get_grants(&self, device_id: &str) -> Result<Vec<GrantItem>>;
    /// Empty list = all. Returns the state read back for the items applied.
    async fn apply_grants(&self, device_id: &str, items: &[String]) -> Result<Vec<GrantItem>>;
    async fn set_screen_power(&self, device_id: &str, on: bool) -> Result<()>;

    // --- org.tether.Device1: apps and phone audio (M4.2) --------------------------

    /// Launchable apps (needs capability `apps`, not adb).
    async fn get_apps(&self, device_id: &str) -> Result<Vec<AppInfo>>;
    /// Launch an app on the phone's main display.
    async fn start_app(&self, device_id: &str, package: &str) -> Result<()>;
    /// `PhoneAudio` property: play the phone's audio on this PC.
    async fn set_phone_audio(&self, device_id: &str, on: bool) -> Result<()>;

    // --- phone as webcam (M4.3) ----------------------------------------------------

    /// `Device1.Webcam` property: use this phone's camera as the PC's webcam.
    async fn set_webcam(&self, device_id: &str, on: bool) -> Result<()>;
    /// `Device1.ConfigureWebcam`: change any of the `WebcamSettings` keys.
    async fn configure_webcam(&self, device_id: &str, config: WebcamConfig) -> Result<()>;
    /// `Daemon1.SetUpWebcam`: returns when the set-up script has finished
    /// (after the password prompt). A dismissed prompt fails with
    /// `cancelled` ([`webcam::is_cancelled`]).
    async fn set_up_webcam(&self, action: WebcamSetupAction) -> Result<()>;
    /// `Daemon1.RefreshWebcamSetup`: read the machine's state again.
    async fn refresh_webcam_setup(&self) -> Result<()>;

    // --- service lifecycle -------------------------------------------------

    /// Try to get the daemon running: `systemctl --user start tetherd` plus a
    /// D-Bus activation attempt. Returns `Ok` when the daemon answered.
    async fn start_service(&self) -> Result<DaemonInfo>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_round_trips() {
        for m in ClipboardSyncMode::ALL {
            assert_eq!(ClipboardSyncMode::parse(m.as_str()), m);
        }
        for k in MediaKind::ALL {
            assert_eq!(MediaKind::parse(k.as_str()), k);
        }
        for f in [
            DndFilter::All,
            DndFilter::Priority,
            DndFilter::Alarms,
            DndFilter::None,
            DndFilter::Unknown,
        ] {
            assert_eq!(DndFilter::parse(f.as_str()), f);
        }
        for s in [
            TransferState::Offered,
            TransferState::Accepted,
            TransferState::Running,
            TransferState::Done,
            TransferState::Failed,
            TransferState::Cancelled,
            TransferState::Rejected,
        ] {
            assert_eq!(TransferState::parse(s.as_str()), s);
        }
        for t in [
            MessageType::Inbox,
            MessageType::Sent,
            MessageType::Draft,
            MessageType::Outbox,
            MessageType::Failed,
            MessageType::Queued,
        ] {
            assert_eq!(MessageType::parse(t.as_str()), t);
        }
        assert!(ClipboardSyncMode::Both.allows_to_phone());
        assert!(!ClipboardSyncMode::FromPhone.allows_to_phone());
        assert!(DndFilter::Priority.is_on());
        assert!(!DndFilter::All.is_on());
    }

    #[test]
    fn media_position_extrapolates_while_playing() {
        let s = MediaSession {
            playing: true,
            position_ms: 10_000,
            position_ts_ms: 1_000_000,
            duration_ms: 200_000,
            playback_speed: 1.0,
            ..Default::default()
        };
        assert_eq!(s.position_at(1_005_000), 15_000);
        let paused = MediaSession {
            playing: false,
            ..s.clone()
        };
        assert_eq!(paused.position_at(1_005_000), 10_000);
        // Clamped to the duration.
        assert_eq!(s.position_at(2_000_000), 200_000);
    }

    #[test]
    fn transfer_fraction_and_title() {
        let mut t = Transfer {
            bytes_done: 50,
            bytes_total: 200,
            ..Default::default()
        };
        assert!((t.fraction() - 0.25).abs() < f64::EPSILON);
        assert_eq!(t.title(), "Transfer");
        t.files.push(TransferFile {
            name: "a.jpg".into(),
            ..Default::default()
        });
        assert_eq!(t.title(), "a.jpg");
        t.files.push(TransferFile::default());
        assert_eq!(t.title(), "2 files");
        assert!(TransferState::Running.is_active());
        assert!(!TransferState::Done.is_active());
    }
}
