// SPDX-License-Identifier: GPL-3.0-or-later
//! Mirrors phone notifications to `org.freedesktop.Notifications` and routes
//! desktop interactions (actions, replies, dismissals) back to the phone.
//! Also posts the daemon's own notifications: new messages (with a Reply
//! action), received files (Open folder), pairing requests (Confirm/Reject),
//! incoming calls (Answer/Decline) and missed calls (Call back).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use futures::StreamExt;
use tether_core::{Core, Notification};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use zbus::zvariant::Value;
use zbus::Connection;

use crate::dbus::device_path;

/// Longest we wait for the notification server to answer `Notify`. The
/// bridge posts inline, so a stalled server must not hold up later events
/// (an incoming call behind a slow mirrored notification).
const NOTIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

/// `Notify` with [`NOTIFY_TIMEOUT`].
async fn capped<T>(f: impl std::future::Future<Output = zbus::Result<T>>) -> zbus::Result<T> {
    tokio::time::timeout(NOTIFY_TIMEOUT, f)
        .await
        .unwrap_or_else(|_| {
            Err(zbus::Error::Failure(
                "notification server did not answer".into(),
            ))
        })
}

/// Desktop-entry hint for notifications from Tether.
pub const DESKTOP_ENTRY: &str = "org.tether.Tether";

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications",
    gen_blocking = false
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
    fn close_notification(&self, id: u32) -> zbus::Result<()>;
    fn get_capabilities(&self) -> zbus::Result<Vec<String>>;
    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
    /// KDE extension emitted when the user used an inline reply.
    #[zbus(signal)]
    fn notification_replied(&self, id: u32, text: String) -> zbus::Result<()>;
}

/// What a desktop notification stands for.
#[derive(Clone, Debug)]
enum Kind {
    /// A mirrored phone notification.
    Phone {
        /// Index of the remote-input action used for inline replies, if any.
        reply_index: Option<i32>,
    },
    /// A new incoming message of a thread (`key` = `thread:<thread_id>`).
    Message,
    /// A received file.
    File { path: PathBuf },
    /// A pairing request from the phone (`key` = `pair`).
    Pair,
    /// A ringing call (`key` = `call:<call_id>`).
    Call { call_id: String },
    /// A missed call (`key` = `missed:<call_id>`).
    MissedCall { number: String },
}

/// A call-related action the user took on a desktop notification; handled
/// by the calls feature (which tracks the resulting `CallCommand`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallNotifAction {
    /// Answer the ringing call.
    Answer { device_id: String, call_id: String },
    /// Decline the ringing call.
    Decline { device_id: String, call_id: String },
    /// Call the number back.
    CallBack { device_id: String, number: String },
}

/// One desktop notification posted by the daemon.
#[derive(Clone, Debug)]
struct Mirrored {
    device_id: String,
    key: String,
    kind: Kind,
}

#[derive(Default)]
struct MirrorState {
    by_key: HashMap<(String, String), u32>,
    by_id: HashMap<u32, Mirrored>,
}

/// Bridge between the core and the desktop notification server.
pub struct NotificationMirror {
    proxy: NotificationsProxy<'static>,
    conn: Connection,
    core: Core,
    inline_reply: bool,
    state: Mutex<MirrorState>,
    call_actions: OnceLock<mpsc::UnboundedSender<CallNotifAction>>,
}

impl NotificationMirror {
    /// Connect to the notification server on the session bus and start
    /// listening for its signals.
    pub async fn new(conn: Connection, core: Core) -> anyhow::Result<std::sync::Arc<Self>> {
        let proxy = NotificationsProxy::new(&conn).await?;
        let caps = proxy.get_capabilities().await.unwrap_or_default();
        let inline_reply = caps.iter().any(|c| c == "inline-reply");
        info!("notification server capabilities: {:?}", caps);
        let this = std::sync::Arc::new(Self {
            proxy,
            conn,
            core,
            inline_reply,
            state: Mutex::new(MirrorState::default()),
            call_actions: OnceLock::new(),
        });
        tokio::spawn(this.clone().signal_loop());
        Ok(this)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MirrorState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Show or update a phone notification on the desktop.
    pub async fn post(&self, device_id: &str, n: &Notification) {
        let p = &n.posted;
        let replaces = self
            .lock()
            .by_key
            .get(&(device_id.to_string(), p.key.clone()))
            .copied()
            .unwrap_or(0);

        let summary = if p.title.trim().is_empty() {
            p.app_name.clone()
        } else {
            p.title.clone()
        };
        let body = if p.big_text.trim().is_empty() {
            p.text.clone()
        } else {
            p.big_text.clone()
        };

        let mut actions: Vec<String> = Vec::new();
        if p.has_content_intent {
            actions.push("default".into());
            actions.push("Open on phone".into());
        }
        let mut reply_index = None;
        for a in &p.actions {
            if a.remote_input {
                if self.inline_reply && reply_index.is_none() {
                    reply_index = Some(a.index as i32);
                    actions.push("inline-reply".into());
                } else {
                    actions.push(format!("reply-{}", a.index));
                }
            } else {
                actions.push(format!("action-{}", a.index));
            }
            actions.push(a.title.clone());
        }

        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("desktop-entry", Value::from(DESKTOP_ENTRY));
        if p.conversation {
            hints.insert("category", Value::from("im.received"));
        }
        let icon = n
            .icon_path
            .as_ref()
            .or(n.app_icon_path.as_ref())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !icon.is_empty() {
            hints.insert("image-path", Value::from(icon.clone()));
        }
        if let Some(a) = p.actions.iter().find(|a| a.remote_input) {
            if self.inline_reply {
                let placeholder = if a.placeholder.is_empty() {
                    "Reply".to_string()
                } else {
                    a.placeholder.clone()
                };
                hints.insert("x-kde-reply-placeholder-text", Value::from(placeholder));
            }
        }
        let timeout = if p.conversation { 0 } else { -1 };
        let action_refs: Vec<&str> = actions.iter().map(String::as_str).collect();
        match capped(self.proxy.notify(
            "Tether",
            replaces,
            &icon,
            &summary,
            &body,
            &action_refs,
            hints,
            timeout,
        ))
        .await
        {
            Ok(id) => {
                let mut st = self.lock();
                if replaces != 0 && replaces != id {
                    st.by_id.remove(&replaces);
                }
                st.by_key.insert((device_id.to_string(), p.key.clone()), id);
                st.by_id.insert(
                    id,
                    Mirrored {
                        device_id: device_id.to_string(),
                        key: p.key.clone(),
                        kind: Kind::Phone { reply_index },
                    },
                );
            }
            Err(e) => warn!("desktop Notify failed: {e}"),
        }
    }

    /// Post (or replace) a notification keyed by `(device_id, key)`.
    #[allow(clippy::too_many_arguments)]
    async fn post_keyed(
        &self,
        device_id: &str,
        key: &str,
        kind: Kind,
        icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        mut hints: HashMap<&str, Value<'_>>,
        timeout: i32,
    ) {
        let replaces = self
            .lock()
            .by_key
            .get(&(device_id.to_string(), key.to_string()))
            .copied()
            .unwrap_or(0);
        hints.insert("desktop-entry", Value::from(DESKTOP_ENTRY));
        match capped(self.proxy.notify(
            "Tether", replaces, icon, summary, body, actions, hints, timeout,
        ))
        .await
        {
            Ok(id) => {
                debug!("posted desktop notification {id} ({key}): {summary}");
                let mut st = self.lock();
                if replaces != 0 && replaces != id {
                    st.by_id.remove(&replaces);
                }
                st.by_key
                    .insert((device_id.to_string(), key.to_string()), id);
                st.by_id.insert(
                    id,
                    Mirrored {
                        device_id: device_id.to_string(),
                        key: key.to_string(),
                        kind,
                    },
                );
            }
            Err(e) => warn!("desktop Notify failed: {e}"),
        }
    }

    /// New incoming message: one notification per thread, with a Reply
    /// action that emits `ReplyRequested("thread:<thread_id>")`.
    pub async fn post_message(
        &self,
        device_id: &str,
        thread_id: &str,
        sender: &str,
        snippet: &str,
        icon_path: &str,
    ) {
        let key = format!("thread:{thread_id}");
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("category", Value::from("im.received"));
        if !icon_path.is_empty() {
            hints.insert("image-path", Value::from(icon_path.to_string()));
        }
        let icon = if icon_path.is_empty() {
            "mail-message-new"
        } else {
            icon_path
        };
        self.post_keyed(
            device_id,
            &key,
            Kind::Message,
            icon,
            sender,
            snippet,
            &["default", "Open", "reply", "Reply"],
            hints,
            0,
        )
        .await;
    }

    /// A file landed in the download directory.
    pub async fn post_file_received(&self, phone_name: &str, path: &Path) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let key = format!("file:{}", path.display());
        let hints: HashMap<&str, Value<'_>> = HashMap::new();
        self.post_keyed(
            "",
            &key,
            Kind::File {
                path: path.to_path_buf(),
            },
            "document-save",
            &format!("File received from {phone_name}"),
            &name,
            &["default", "Open", "open-folder", "Open folder"],
            hints,
            -1,
        )
        .await;
    }

    /// The phone asks to pair; show the code with Confirm/Reject.
    pub async fn post_pair_request(&self, device_id: &str, name: &str, sas: &str) {
        let body = if sas.len() == 6 {
            format!(
                "Code {} {}. Confirm if {name} shows the same code.",
                &sas[..3],
                &sas[3..]
            )
        } else {
            format!("Code {sas}. Confirm if {name} shows the same code.")
        };
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("urgency", Value::U8(2));
        self.post_keyed(
            device_id,
            "pair",
            Kind::Pair,
            "phone",
            &format!("Pairing request from {name}"),
            &body,
            &["confirm", "Confirm", "reject", "Reject"],
            hints,
            0,
        )
        .await;
    }

    /// Where Answer/Decline/Call back actions go (set once by the calls feature).
    pub fn set_call_actions(&self, tx: mpsc::UnboundedSender<CallNotifAction>) {
        let _ = self.call_actions.set(tx);
    }

    /// Incoming call: critical, `call.incoming`, Answer/Decline; replaces
    /// itself per call and stays until [`Self::close_incoming_call`].
    pub async fn post_incoming_call(
        &self,
        device_id: &str,
        call_id: &str,
        caller: &str,
        detail: &str,
        icon_path: &str,
    ) {
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("urgency", Value::U8(2));
        hints.insert("category", Value::from("call.incoming"));
        hints.insert("resident", Value::Bool(true));
        // The desktop plays our own ringtone; no notification sound on top.
        hints.insert("suppress-sound", Value::Bool(true));
        if !icon_path.is_empty() {
            hints.insert("image-path", Value::from(icon_path.to_string()));
        }
        self.post_keyed(
            device_id,
            &format!("call:{call_id}"),
            Kind::Call {
                call_id: call_id.to_string(),
            },
            "call-start",
            &format!("Incoming call from {caller}"),
            detail,
            &["answer", "Answer", "decline", "Decline"],
            hints,
            0,
        )
        .await;
    }

    /// The call stopped ringing: withdraw its notification.
    pub async fn close_incoming_call(&self, device_id: &str, call_id: &str) {
        self.close(device_id, &format!("call:{call_id}")).await;
    }

    /// Missed call with a Call back action (when the number is known).
    pub async fn post_missed_call(
        &self,
        device_id: &str,
        call_id: &str,
        caller: &str,
        number: &str,
        icon_path: &str,
    ) {
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("category", Value::from("call.unanswered"));
        if !icon_path.is_empty() {
            hints.insert("image-path", Value::from(icon_path.to_string()));
        }
        let actions: &[&str] = if number.trim().is_empty() {
            &[]
        } else {
            &["callback", "Call back"]
        };
        self.post_keyed(
            device_id,
            &format!("missed:{call_id}"),
            Kind::MissedCall {
                number: number.to_string(),
            },
            "call-missed",
            &format!("Missed call from {caller}"),
            if caller == number { "" } else { number },
            actions,
            hints,
            0,
        )
        .await;
    }

    fn send_call_action(&self, a: CallNotifAction) {
        match self.call_actions.get() {
            Some(tx) => {
                let _ = tx.send(a);
            }
            None => debug!("call notification action without a handler: {a:?}"),
        }
    }

    /// Pairing ended: withdraw the request notification.
    pub async fn close_pair_request(&self, device_id: &str) {
        self.close(device_id, "pair").await;
    }

    /// The phone removed a notification: close the desktop one.
    pub async fn close(&self, device_id: &str, key: &str) {
        let id = {
            let mut st = self.lock();
            let id = st.by_key.remove(&(device_id.to_string(), key.to_string()));
            if let Some(id) = id {
                st.by_id.remove(&id);
            }
            id
        };
        if let Some(id) = id {
            if let Err(e) = self.proxy.close_notification(id).await {
                debug!("CloseNotification({id}) failed: {e}");
            }
        }
    }

    /// Forget all mirrored notifications of a device (without closing them).
    pub fn forget_device(&self, device_id: &str) {
        let mut st = self.lock();
        st.by_key.retain(|(d, _), _| d != device_id);
        st.by_id.retain(|_, m| m.device_id != device_id);
    }

    /// Plain informational notification from the daemon itself.
    pub async fn simple(&self, icon: &str, summary: &str, body: &str) {
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("desktop-entry", Value::from(DESKTOP_ENTRY));
        if let Err(e) = capped(
            self.proxy
                .notify("Tether", 0, icon, summary, body, &[], hints, -1),
        )
        .await
        {
            warn!("desktop Notify failed: {e}");
        }
    }

    async fn signal_loop(self: std::sync::Arc<Self>) {
        let (mut invoked, mut closed, mut replied) = match tokio::try_join!(
            self.proxy.receive_action_invoked(),
            self.proxy.receive_notification_closed(),
            self.proxy.receive_notification_replied(),
        ) {
            Ok(s) => s,
            Err(e) => {
                warn!("cannot subscribe to notification server signals: {e}");
                return;
            }
        };
        loop {
            tokio::select! {
                Some(sig) = invoked.next() => {
                    if let Ok(a) = sig.args() {
                        self.on_action(a.id, &a.action_key).await;
                    }
                }
                Some(sig) = closed.next() => {
                    if let Ok(a) = sig.args() {
                        self.on_closed(a.id, a.reason);
                    }
                }
                Some(sig) = replied.next() => {
                    if let Ok(a) = sig.args() {
                        self.on_replied(a.id, &a.text);
                    }
                }
                else => break,
            }
        }
    }

    async fn on_action(&self, id: u32, action: &str) {
        let Some(m) = self.lock().by_id.get(&id).cloned() else {
            return;
        };
        debug!(
            "desktop action {action:?} on {} / {}",
            &m.device_id[..m.device_id.len().min(8)],
            m.key
        );
        match &m.kind {
            Kind::Phone { .. } => {
                if action == "default" {
                    self.consume(id);
                    if let Err(e) = self
                        .core
                        .activate_notification(&m.device_id, &m.key, -1, "")
                    {
                        warn!("open on phone failed: {e}");
                    }
                } else if let Some(i) = action
                    .strip_prefix("action-")
                    .and_then(|s| s.parse::<i32>().ok())
                {
                    self.consume(id);
                    if let Err(e) = self.core.activate_notification(&m.device_id, &m.key, i, "") {
                        warn!("notification action failed: {e}");
                    }
                } else if action.starts_with("reply-") {
                    self.consume(id);
                    self.emit_reply_requested(&m).await;
                } else if action == "inline-reply" {
                    // KDE delivers the text through NotificationReplied; nothing to do here.
                }
            }
            Kind::Message => {
                // Both "Open" and "Reply" hand the thread to the GTK app.
                self.consume(id);
                self.emit_reply_requested(&m).await;
            }
            Kind::File { path } => {
                self.consume(id);
                let target = if action == "open-folder" {
                    path.parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| path.clone())
                } else {
                    path.clone()
                };
                open_with_xdg(&target);
            }
            Kind::Call { call_id } => {
                self.consume(id);
                let device_id = m.device_id.clone();
                let call_id = call_id.clone();
                match action {
                    "answer" => {
                        self.send_call_action(CallNotifAction::Answer { device_id, call_id })
                    }
                    "decline" => {
                        self.send_call_action(CallNotifAction::Decline { device_id, call_id })
                    }
                    _ => {}
                }
            }
            Kind::MissedCall { number } => {
                self.consume(id);
                if action == "callback" {
                    self.send_call_action(CallNotifAction::CallBack {
                        device_id: m.device_id.clone(),
                        number: number.clone(),
                    });
                }
            }
            Kind::Pair => {
                self.consume(id);
                let r = if action == "confirm" {
                    self.core.confirm_pair(&m.device_id)
                } else {
                    self.core.reject_pair(&m.device_id)
                };
                if let Err(e) = r {
                    warn!("pairing action {action:?} failed: {e}");
                }
            }
        }
    }

    fn on_replied(&self, id: u32, text: &str) {
        let Some(m) = self.lock().by_id.get(&id).cloned() else {
            return;
        };
        self.consume(id);
        let Kind::Phone { reply_index } = m.kind else {
            debug!("inline reply on a non-phone notification ignored");
            return;
        };
        let index = reply_index.unwrap_or(0);
        if let Err(e) = self
            .core
            .activate_notification(&m.device_id, &m.key, index, text)
        {
            warn!("inline reply failed: {e}");
        }
    }

    fn on_closed(&self, id: u32, reason: u32) {
        let m = {
            let mut st = self.lock();
            let m = st.by_id.remove(&id);
            if let Some(m) = &m {
                st.by_key.remove(&(m.device_id.clone(), m.key.clone()));
            }
            m
        };
        let Some(m) = m else { return };
        if reason == 2 && matches!(m.kind, Kind::Phone { .. }) {
            debug!("desktop dismissed {} / {}", &m.device_id[..8], m.key);
            if let Err(e) = self.core.dismiss_notification(&m.device_id, &m.key) {
                debug!("dismiss on phone failed: {e}");
            }
        }
    }

    /// Drop the id mapping after an action so the following `NotificationClosed`
    /// is not mistaken for a user dismissal.
    fn consume(&self, id: u32) {
        let mut st = self.lock();
        if let Some(m) = st.by_id.remove(&id) {
            st.by_key.remove(&(m.device_id, m.key));
        }
    }

    async fn emit_reply_requested(&self, m: &Mirrored) {
        let path = device_path(&m.device_id);
        match self
            .conn
            .object_server()
            .interface::<_, crate::dbus::device::DeviceIface>(path)
            .await
        {
            Ok(iface) => {
                use crate::dbus::device::DeviceIfaceSignals;
                if let Err(e) = iface.reply_requested(m.key.clone()).await {
                    warn!("ReplyRequested signal failed: {e}");
                }
            }
            Err(e) => debug!("no D-Bus object for device: {e}"),
        }
    }
}

/// Open a file or folder with the desktop's default handler (detached).
fn open_with_xdg(path: &Path) {
    match tokio::process::Command::new("xdg-open")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
        Err(e) => warn!("xdg-open {}: {e}", path.display()),
    }
}
