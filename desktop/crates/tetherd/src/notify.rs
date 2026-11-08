// SPDX-License-Identifier: GPL-3.0-or-later
//! Mirrors phone notifications to `org.freedesktop.Notifications` and routes
//! desktop interactions (actions, replies, dismissals) back to the phone.

use std::collections::HashMap;
use std::sync::Mutex;

use futures::StreamExt;
use tether_core::{Core, Notification};
use tracing::{debug, info, warn};
use zbus::zvariant::Value;
use zbus::Connection;

use crate::dbus::device_path;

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

/// One mirrored notification.
#[derive(Clone, Debug)]
struct Mirrored {
    device_id: String,
    key: String,
    /// Index of the remote-input action used for inline replies, if any.
    reply_index: Option<i32>,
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
        match self
            .proxy
            .notify(
                "Tether",
                replaces,
                &icon,
                &summary,
                &body,
                &action_refs,
                hints,
                timeout,
            )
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
                        reply_index,
                    },
                );
            }
            Err(e) => warn!("desktop Notify failed: {e}"),
        }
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
        if let Err(e) = self
            .proxy
            .notify("Tether", 0, icon, summary, body, &[], hints, -1)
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
            &m.device_id[..8],
            m.key
        );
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

    fn on_replied(&self, id: u32, text: &str) {
        let Some(m) = self.lock().by_id.get(&id).cloned() else {
            return;
        };
        self.consume(id);
        let index = m.reply_index.unwrap_or(0);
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
        if reason == 2 {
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
