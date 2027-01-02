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
use zbus::Connection;
use zbus::Variant;

use tether_i18n::{gettext, gettext_f};

use crate::dbus::{device_path, short_id};
use crate::notify_group::{self, Alerts, Effect, Grouper, Render};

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

/// `app_name` of our notifications: what a server without desktop-entry
/// support shows as their source.
const APP_NAME: &str = "Tetheron";

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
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
        hints: HashMap<&str, Variant<'_>>,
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

/// What a desktop notification of the daemon's own stands for (mirrored
/// phone notifications live in [`Grouper`]).
#[derive(Clone, Debug)]
enum Kind {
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
    /// Mirrored phone notifications and their groups.
    groups: Grouper,
    /// What was shown already (reconnect snapshots do not alert again).
    alerts: Alerts,
}

/// Bridge between the core and the desktop notification server.
pub struct NotificationMirror {
    proxy: NotificationsProxy<'static>,
    conn: Connection,
    core: Core,
    inline_reply: bool,
    /// The server renders markup in bodies: phone text must be escaped.
    body_markup: bool,
    state: Mutex<MirrorState>,
    call_actions: OnceLock<mpsc::UnboundedSender<CallNotifAction>>,
}

// All desktop notifications use the same D-Bus text boundary.
#[allow(clippy::too_many_arguments)]
async fn notify_dbus(
    proxy: &NotificationsProxy<'_>,
    app_name: &str,
    replaces_id: u32,
    app_icon: &str,
    summary: &str,
    body: &str,
    actions: &[&str],
    hints: HashMap<&str, Variant<'_>>,
    expire_timeout: i32,
) -> zbus::Result<u32> {
    use crate::dbus::{dbus_text, dicts::sanitize_variant};
    let app_name = dbus_text(app_name);
    let app_icon = dbus_text(app_icon);
    let summary = dbus_text(summary);
    let body = dbus_text(body);
    let actions: Vec<_> = actions.iter().map(|a| dbus_text(a)).collect();
    let action_refs: Vec<_> = actions.iter().map(|a| a.as_ref()).collect();
    // Hint keys are constants; sanitize every nested value.
    let hints = hints
        .into_iter()
        .map(|(key, value)| Ok((key, sanitize_variant(value)?)))
        .collect::<zbus::Result<HashMap<_, _>>>()?;
    proxy
        .notify(
            &app_name,
            replaces_id,
            &app_icon,
            &summary,
            &body,
            &action_refs,
            hints,
            expire_timeout,
        )
        .await
}

impl NotificationMirror {
    /// Connect to the notification server on the session bus and start
    /// listening for its signals.
    pub async fn new(conn: Connection, core: Core) -> anyhow::Result<std::sync::Arc<Self>> {
        let proxy = NotificationsProxy::new(&conn).await?;
        let caps = proxy.get_capabilities().await.unwrap_or_default();
        let inline_reply = caps.iter().any(|c| c == "inline-reply");
        let body_markup = caps.iter().any(|c| c == "body-markup");
        info!("notification server capabilities: {:?}", caps);
        let this = std::sync::Arc::new(Self {
            proxy,
            conn,
            core,
            inline_reply,
            body_markup,
            state: Mutex::new(MirrorState::default()),
            call_actions: OnceLock::new(),
        });
        tokio::spawn(this.clone().signal_loop());
        Ok(this)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MirrorState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Text from the phone as a notification body.
    fn body_text(&self, text: &str) -> String {
        if self.body_markup {
            notify_group::escape_markup(text)
        } else {
            text.to_string()
        }
    }

    /// Name of the phone, when notifications of several phones can mix.
    fn phone_label(&self, device_id: &str) -> Option<String> {
        let devices = self.core.devices();
        if devices.iter().filter(|d| d.paired).count() < 2 {
            return None;
        }
        devices
            .into_iter()
            .find(|d| d.id == device_id)
            .map(|d| d.name)
            .filter(|n| !n.trim().is_empty())
    }

    /// The device connected: what it sends first is its snapshot of the
    /// notifications that exist already. Once that is in, desktop
    /// notifications of ones the phone no longer has are closed.
    pub fn session_started(self: &std::sync::Arc<Self>, device_id: &str) {
        self.lock()
            .alerts
            .session_started(device_id, tether_core::now_ms());
        let this = self.clone();
        let device_id = device_id.to_string();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(
                notify_group::SNAPSHOT_WINDOW_MS,
            ))
            .await;
            let effects: Vec<Effect> = {
                let mut st = this.lock();
                let gone = st.alerts.prune(&device_id);
                gone.iter()
                    .filter_map(|key| st.groups.removed(&device_id, key))
                    .collect()
            };
            this.apply(effects).await;
        });
    }

    /// Show or update a phone notification on the desktop. With `grouping`
    /// the notifications of one app share one desktop notification.
    pub async fn post(&self, device_id: &str, n: &Notification, grouping: bool) {
        let effects = {
            let mut st = self.lock();
            let on_screen = st.groups.on_screen(device_id, &n.posted.key);
            if !st
                .alerts
                .should_show(device_id, &n.posted, on_screen, tether_core::now_ms())
            {
                debug!("notification {} not shown again", n.posted.key);
                return;
            }
            st.groups.post(device_id, n, grouping)
        };
        self.apply(effects).await;
    }

    /// The phone removed a notification: close or refresh the desktop one.
    pub async fn phone_removed(&self, device_id: &str, key: &str) {
        let effect = {
            let mut st = self.lock();
            st.alerts.removed(device_id, key);
            st.groups.removed(device_id, key)
        };
        self.apply(effect.into_iter().collect()).await;
    }

    async fn apply(&self, effects: Vec<Effect>) {
        for e in effects {
            match e {
                Effect::Close(id) => {
                    if let Err(e) = capped(self.proxy.close_notification(id)).await {
                        debug!("CloseNotification({id}) failed: {e}");
                    }
                }
                Effect::Render(r) => self.render(r).await,
            }
        }
    }

    async fn render(&self, r: Render) {
        let phone = self.phone_label(&r.slot.device);
        let view = notify_group::view(&r.members, self.inline_reply, phone.as_deref());
        let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
        hints.insert("desktop-entry", Variant::from(DESKTOP_ENTRY));
        if view.conversation {
            hints.insert("category", Variant::from("im.received"));
        }
        if !view.icon.is_empty() {
            hints.insert("image-path", Variant::from(view.icon.clone()));
        }
        if let Some(placeholder) = &view.reply_placeholder {
            hints.insert(
                "x-kde-reply-placeholder-text",
                Variant::from(placeholder.clone()),
            );
        }
        if r.quiet || view.silent {
            // A refresh after a removal, or one the phone showed silently.
            hints.insert("suppress-sound", Variant::Bool(true));
            hints.insert("urgency", Variant::U8(0));
        }
        let timeout = if view.conversation { 0 } else { -1 };
        let action_refs: Vec<&str> = view.actions.iter().map(String::as_str).collect();
        let body = self.body_text(&view.body);
        match capped(notify_dbus(
            &self.proxy,
            APP_NAME,
            r.replaces,
            &view.icon,
            &view.summary,
            &body,
            &action_refs,
            hints,
            timeout,
        ))
        .await
        {
            Ok(id) => {
                if !self.lock().groups.posted(&r.slot, id) {
                    // Removed on the phone while the server was answering.
                    if let Err(e) = capped(self.proxy.close_notification(id)).await {
                        debug!("CloseNotification({id}) failed: {e}");
                    }
                }
            }
            Err(e) => {
                warn!("desktop Notify failed: {e}");
                self.lock().groups.failed(&r.slot);
            }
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
        mut hints: HashMap<&str, Variant<'_>>,
        timeout: i32,
    ) {
        let replaces = self
            .lock()
            .by_key
            .get(&(device_id.to_string(), key.to_string()))
            .copied()
            .unwrap_or(0);
        hints.insert("desktop-entry", Variant::from(DESKTOP_ENTRY));
        match capped(notify_dbus(
            &self.proxy,
            APP_NAME,
            replaces,
            icon,
            summary,
            body,
            actions,
            hints,
            timeout,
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
        let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
        hints.insert("category", Variant::from("im.received"));
        if !icon_path.is_empty() {
            hints.insert("image-path", Variant::from(icon_path.to_string()));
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
            &self.body_text(snippet),
            &["default", &gettext("Open"), "reply", &gettext("Reply")],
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
        let hints: HashMap<&str, Variant<'_>> = HashMap::new();
        // Translators: {device} is the name of a phone; title of a notification.
        let summary = gettext_f("File received from {device}", &[("device", &phone_name)]);
        self.post_keyed(
            "",
            &key,
            Kind::File {
                path: path.to_path_buf(),
            },
            "document-save",
            &summary,
            &name,
            &[
                "default",
                &gettext("Open"),
                "open-folder",
                &gettext("Open folder"),
            ],
            hints,
            -1,
        )
        .await;
    }

    /// The phone asks to pair; show the code with Confirm/Reject.
    pub async fn post_pair_request(&self, device_id: &str, name: &str, sas: &str) {
        let body = match (sas.len(), sas.split_at_checked(3)) {
            (6, Some((a, b))) => {
                let code = format!("{a} {b}");
                // Translators: {code} is the six-digit pairing code, {device} the name of a phone.
                gettext_f(
                    "Code {code}. Confirm if {device} shows the same code.",
                    &[("code", &code), ("device", &name)],
                )
            }
            _ => gettext_f(
                "Code {code}. Confirm if {device} shows the same code.",
                &[("code", &sas), ("device", &name)],
            ),
        };
        let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
        hints.insert("urgency", Variant::U8(2));
        // Translators: {device} is the name of a phone; title of a notification.
        let summary = gettext_f("Pairing request from {device}", &[("device", &name)]);
        self.post_keyed(
            device_id,
            "pair",
            Kind::Pair,
            "phone",
            &summary,
            &body,
            &["confirm", &gettext("Confirm"), "reject", &gettext("Reject")],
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
        let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
        hints.insert("urgency", Variant::U8(2));
        hints.insert("category", Variant::from("call.incoming"));
        hints.insert("resident", Variant::Bool(true));
        // The desktop plays our own ringtone; no notification sound on top.
        hints.insert("suppress-sound", Variant::Bool(true));
        if !icon_path.is_empty() {
            hints.insert("image-path", Variant::from(icon_path.to_string()));
        }
        // Translators: {caller} is a contact name or a phone number; title of a notification.
        let summary = gettext_f("Incoming call from {caller}", &[("caller", &caller)]);
        self.post_keyed(
            device_id,
            &format!("call:{call_id}"),
            Kind::Call {
                call_id: call_id.to_string(),
            },
            "call-start",
            &summary,
            detail,
            &[
                "answer",
                // Translators: button on the notification of an incoming call (verb).
                &gettext("Answer"),
                "decline",
                &gettext("Decline"),
            ],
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
        let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
        hints.insert("category", Variant::from("call.unanswered"));
        if !icon_path.is_empty() {
            hints.insert("image-path", Variant::from(icon_path.to_string()));
        }
        let call_back = gettext("Call back");
        let actions: &[&str] = if number.trim().is_empty() {
            &[]
        } else {
            &["callback", &call_back]
        };
        // Translators: {caller} is a contact name or a phone number; title of a notification.
        let summary = gettext_f("Missed call from {caller}", &[("caller", &caller)]);
        self.post_keyed(
            device_id,
            &format!("missed:{call_id}"),
            Kind::MissedCall {
                number: number.to_string(),
            },
            "call-missed",
            &summary,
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

    /// Close one of the daemon's own notifications.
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
            if let Err(e) = capped(self.proxy.close_notification(id)).await {
                debug!("CloseNotification({id}) failed: {e}");
            }
        }
    }

    /// Forget all mirrored notifications of a device (without closing them).
    pub fn forget_device(&self, device_id: &str) {
        let mut st = self.lock();
        st.by_key.retain(|(d, _), _| d != device_id);
        st.by_id.retain(|_, m| m.device_id != device_id);
        st.groups.forget_device(device_id);
        st.alerts.forget_device(device_id);
    }

    /// Plain informational notification from the daemon itself.
    pub async fn simple(&self, icon: &str, summary: &str, body: &str) {
        let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
        hints.insert("desktop-entry", Variant::from(DESKTOP_ENTRY));
        if let Err(e) = capped(notify_dbus(
            &self.proxy,
            APP_NAME,
            0,
            icon,
            summary,
            body,
            &[],
            hints,
            -1,
        ))
        .await
        {
            warn!("desktop Notify failed: {e}");
        }
    }

    /// [`NotificationMirror::simple`] with a body that is plain text (file
    /// names, messages of errors), not markup.
    pub async fn simple_text(&self, icon: &str, summary: &str, body: &str) {
        self.simple(icon, summary, &self.body_text(body)).await;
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

    /// An action on a mirrored phone notification (or group): it goes to
    /// the newest member.
    async fn on_phone_action(&self, id: u32, action: &str) -> bool {
        let Some((device_id, members)) = self.lock().groups.peek(id) else {
            return false;
        };
        let Some(newest) = members.last() else {
            return true;
        };
        let key = newest.posted.key.clone();
        debug!(
            "desktop action {action:?} on {} / {key}",
            short_id(&device_id)
        );
        if action == "inline-reply" {
            // KDE delivers the text through NotificationReplied.
            return true;
        }
        // The server closes the notification after an action; that close is
        // not a dismissal.
        self.lock().groups.take(id);
        if action == "default" {
            if let Err(e) = self.core.activate_notification(&device_id, &key, -1, "") {
                warn!("open on phone failed: {e}");
            }
        } else if let Some(i) = action
            .strip_prefix("action-")
            .and_then(|s| s.parse::<i32>().ok())
        {
            if let Err(e) = self.core.activate_notification(&device_id, &key, i, "") {
                warn!("notification action failed: {e}");
            }
        } else if action.starts_with("reply-") {
            self.emit_reply_requested(&device_id, &key).await;
        }
        true
    }

    async fn on_action(&self, id: u32, action: &str) {
        if self.on_phone_action(id, action).await {
            return;
        }
        let Some(m) = self.lock().by_id.get(&id).cloned() else {
            return;
        };
        debug!(
            "desktop action {action:?} on {} / {}",
            short_id(&m.device_id),
            m.key
        );
        match &m.kind {
            Kind::Message => {
                // Both "Open" and "Reply" hand the thread to the GTK app.
                self.consume(id);
                self.emit_reply_requested(&m.device_id, &m.key).await;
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
        let Some((device_id, members)) = self.lock().groups.take(id) else {
            debug!("inline reply on a non-phone notification ignored");
            return;
        };
        let Some(newest) = members.last() else {
            return;
        };
        let index = notify_group::reply_index(&newest.posted).unwrap_or(0);
        if let Err(e) = self
            .core
            .activate_notification(&device_id, &newest.posted.key, index, text)
        {
            warn!("inline reply failed: {e}");
        }
    }

    fn on_closed(&self, id: u32, reason: u32) {
        let phone = {
            let mut st = self.lock();
            let phone = st.groups.take(id);
            if phone.is_none() {
                if let Some(m) = st.by_id.remove(&id) {
                    st.by_key.remove(&(m.device_id, m.key));
                }
            }
            phone
        };
        let Some((device_id, members)) = phone else {
            return;
        };
        // Dismissed by the user: dismiss on the phone what it stood for. A
        // group stands for all of its members, as on Android.
        if reason == 2 {
            for m in &members {
                debug!(
                    "desktop dismissed {} / {}",
                    short_id(&device_id),
                    m.posted.key
                );
                if let Err(e) = self.core.dismiss_notification(&device_id, &m.posted.key) {
                    debug!("dismiss on phone failed: {e}");
                }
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

    async fn emit_reply_requested(&self, device_id: &str, key: &str) {
        let path = device_path(device_id);
        match self
            .conn
            .object_server()
            .interface::<_, crate::dbus::device::DeviceIface>(path)
            .await
        {
            Ok(iface) => {
                use crate::dbus::device::DeviceIfaceSignals;
                if let Err(e) = iface
                    .reply_requested(crate::dbus::dbus_text(key).into_owned())
                    .await
                {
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

#[cfg(test)]
mod dbus_tests {
    use super::*;
    use zbus::OwnedVariant;

    struct SyntheticNotifications;

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl SyntheticNotifications {
        #[allow(clippy::too_many_arguments)]
        fn notify(
            &self,
            app_name: String,
            replaces_id: u32,
            app_icon: String,
            summary: String,
            body: String,
            actions: Vec<String>,
            hints: HashMap<String, OwnedVariant>,
            expire_timeout: i32,
        ) -> u32 {
            let hint = hints
                .get("x-synthetic")
                .and_then(|h| <&str>::try_from(h).ok());
            if app_name == "app�name"
                && replaces_id == 0
                && app_icon == "i�con"
                && summary == "sum�mary"
                && body == "bo�dy"
                && actions == ["default", "act�ion"]
                && hint == Some("hi�nt")
                && expire_timeout == -1
            {
                42
            } else {
                0
            }
        }
    }

    #[tokio::test]
    #[ignore = "requires an isolated session bus: dbus-run-session -- cargo test -p tetherd external_notify_on_session_bus -- --ignored"]
    async fn external_notify_on_session_bus() -> zbus::Result<()> {
        let service = zbus::connection::Builder::session()
            .name("org.freedesktop.Notifications")
            .serve_at("/org/freedesktop/Notifications", SyntheticNotifications)
            .build()
            .await?;
        let client = Connection::session().await?;
        let proxy = NotificationsProxy::new(&client).await?;
        let hints = HashMap::from([("x-synthetic", Variant::from("hi\0nt"))]);
        let id = notify_dbus(
            &proxy,
            "app\0name",
            0,
            "i\0con",
            "sum\0mary",
            "bo\0dy",
            &["default", "act\0ion"],
            hints,
            -1,
        )
        .await?;
        assert_eq!(id, 42);
        drop(service);
        Ok(())
    }
}
