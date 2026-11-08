// SPDX-License-Identifier: GPL-3.0-or-later
//! Backend abstraction between the UI and the `tetherd` daemon.
//!
//! The UI only ever talks to a [`Backend`] trait object. The real
//! implementation ([`dbus::DbusBackend`]) speaks the session D-Bus API
//! documented in `docs/dbus-api.md`; the optional [`mock::MockBackend`]
//! (cargo feature `mock`) fakes the same surface in-process so the UI can be
//! developed without a running daemon.
//!
//! State changes are pushed to the UI as [`BackendEvent`]s over an
//! `async_channel`; the UI consumes them on the GTK main context.

use std::collections::BTreeMap;
use std::fmt;

use async_trait::async_trait;

pub mod dbus;
#[cfg(feature = "mock")]
pub mod mock;

/// Result type used by every backend operation.
pub type Result<T> = std::result::Result<T, BackendError>;

/// Error returned by backend operations.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    /// The daemon is not on the bus (not running and not activatable).
    #[error("Tether service is not running")]
    Unavailable,
    /// The daemon returned an error for this call.
    #[error("{0}")]
    Daemon(String),
    /// Transport / bus level failure.
    #[error("D-Bus error: {0}")]
    Bus(String),
    /// The device the UI referred to is no longer known.
    #[error("unknown device")]
    UnknownDevice,
}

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

/// Typed form of the `a{sv}` notification dict from `docs/dbus-api.md`.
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
}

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
        }
    }
}

/// Sender half handed to a backend implementation.
pub type EventSender = async_channel::Sender<BackendEvent>;
/// Receiver half owned by the UI.
pub type EventReceiver = async_channel::Receiver<BackendEvent>;

/// The daemon surface the UI needs. Mirrors `docs/dbus-api.md` one to one.
#[async_trait]
pub trait Backend: Send + Sync {
    /// Human readable name for logs ("D-Bus" / "mock").
    fn name(&self) -> &'static str;

    // --- org.tether.Daemon1 ------------------------------------------------

    async fn daemon_info(&self) -> Result<DaemonInfo>;
    async fn set_self_name(&self, name: &str) -> Result<()>;
    async fn set_discoverable(&self, discoverable: bool) -> Result<()>;
    async fn set_show_desktop_notifications(&self, show: bool) -> Result<()>;
    async fn list_devices(&self) -> Result<Vec<DeviceSnapshot>>;
    async fn start_discovery(&self) -> Result<()>;
    async fn add_manual_address(&self, address: &str) -> Result<()>;
    async fn generate_pairing_qr(&self) -> Result<String>;
    async fn cancel_pairing_qr(&self) -> Result<()>;

    // --- org.tether.Device1 ------------------------------------------------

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

    // --- service lifecycle -------------------------------------------------

    /// Try to get the daemon running: `systemctl --user start tetherd` plus a
    /// D-Bus activation attempt. Returns `Ok` when the daemon answered.
    async fn start_service(&self) -> Result<DaemonInfo>;
}
