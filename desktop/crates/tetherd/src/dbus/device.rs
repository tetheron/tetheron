// SPDX-License-Identifier: GPL-3.0-or-later
//! `/org/tether/Devices/<id>` — `org.tether.Device1`.

use std::collections::HashMap;
use std::sync::Arc;

use tether_core::{Core, Device, Notification};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};

use super::KnownPackages;
use crate::config::ConfigStore;

/// Per-device interface implementation.
pub struct DeviceIface {
    core: Core,
    id: String,
    config: Arc<ConfigStore>,
    packages: KnownPackages,
}

impl DeviceIface {
    /// New device object.
    pub fn new(core: Core, id: String, config: Arc<ConfigStore>, packages: KnownPackages) -> Self {
        Self {
            core,
            id,
            config,
            packages,
        }
    }

    fn dev(&self) -> Option<Device> {
        self.core.device(&self.id)
    }
}

fn failed(e: impl std::fmt::Display) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(e.to_string())
}

fn put<'a>(map: &mut HashMap<String, OwnedValue>, key: &str, value: impl Into<Value<'a>>) {
    if let Ok(v) = OwnedValue::try_from(value.into()) {
        map.insert(key.to_string(), v);
    }
}

fn path_string(p: &Option<std::path::PathBuf>) -> String {
    p.as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Convert a notification to the `a{sv}` dict described in docs/dbus-api.md.
pub fn notification_dict(n: &Notification) -> HashMap<String, OwnedValue> {
    let p = &n.posted;
    let mut m = HashMap::new();
    put(&mut m, "key", p.key.clone());
    put(&mut m, "package", p.package.clone());
    put(&mut m, "app_name", p.app_name.clone());
    put(&mut m, "title", p.title.clone());
    put(&mut m, "text", p.text.clone());
    put(&mut m, "big_text", p.big_text.clone());
    put(&mut m, "sub_text", p.sub_text.clone());
    put(&mut m, "when_ms", p.when_ms);
    put(&mut m, "category", p.category.clone());
    put(&mut m, "ongoing", p.ongoing);
    put(&mut m, "clearable", p.clearable);
    put(&mut m, "silent", p.silent);
    put(&mut m, "conversation", p.conversation);
    put(&mut m, "conversation_title", p.conversation_title.clone());
    put(&mut m, "icon_path", path_string(&n.icon_path));
    put(&mut m, "app_icon_path", path_string(&n.app_icon_path));
    put(&mut m, "has_content_intent", p.has_content_intent);
    let actions: Vec<(u32, String, bool, String)> = p
        .actions
        .iter()
        .map(|a| {
            (
                a.index,
                a.title.clone(),
                a.remote_input,
                a.placeholder.clone(),
            )
        })
        .collect();
    put(&mut m, "actions", actions);
    let messages: Vec<(String, String, u64, bool)> = p
        .messages
        .iter()
        .map(|x| (x.sender.clone(), x.text.clone(), x.ts_ms, x.from_self))
        .collect();
    put(&mut m, "messages", messages);
    m
}

#[zbus::interface(name = "org.tether.Device1")]
impl DeviceIface {
    #[zbus(property)]
    fn id(&self) -> String {
        self.id.clone()
    }

    #[zbus(property)]
    fn name(&self) -> String {
        self.dev().map(|d| d.name).unwrap_or_default()
    }

    #[zbus(property)]
    fn kind(&self) -> String {
        self.dev()
            .map(|d| d.kind.to_string())
            .unwrap_or_else(|| "unknown".into())
    }

    #[zbus(property)]
    fn paired(&self) -> bool {
        self.dev().is_some_and(|d| d.paired)
    }

    #[zbus(property)]
    fn connected(&self) -> bool {
        self.dev().is_some_and(|d| d.connected)
    }

    #[zbus(property)]
    fn reachable(&self) -> bool {
        self.dev().is_some_and(|d| d.reachable)
    }

    #[zbus(property)]
    fn addresses(&self) -> Vec<String> {
        self.dev()
            .map(|d| d.addrs.iter().map(|a| a.to_string()).collect())
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn pair_state(&self) -> String {
        self.dev()
            .map(|d| d.pair_state.to_string())
            .unwrap_or_else(|| "none".into())
    }

    #[zbus(property)]
    fn pairing_sas(&self) -> String {
        self.dev().and_then(|d| d.sas).unwrap_or_default()
    }

    #[zbus(property)]
    fn battery_level(&self) -> i32 {
        self.dev()
            .and_then(|d| d.battery)
            .map(|b| b.level as i32)
            .unwrap_or(-1)
    }

    #[zbus(property)]
    fn battery_charging(&self) -> bool {
        self.dev()
            .and_then(|d| d.battery)
            .is_some_and(|b| b.charging)
    }

    #[zbus(property)]
    fn model(&self) -> String {
        self.dev()
            .and_then(|d| d.info)
            .map(|i| i.model)
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn manufacturer(&self) -> String {
        self.dev()
            .and_then(|d| d.info)
            .map(|i| i.manufacturer)
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn os_version(&self) -> String {
        self.dev()
            .and_then(|d| d.info)
            .map(|i| i.os_version)
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn capabilities(&self) -> Vec<String> {
        self.dev().map(|d| d.capabilities).unwrap_or_default()
    }

    #[zbus(property)]
    fn last_seen(&self) -> u64 {
        self.dev().map(|d| d.last_seen).unwrap_or(0)
    }

    /// We initiate; `PairingSas` is set once the peer answers.
    async fn request_pair(&self) -> zbus::fdo::Result<()> {
        self.core.request_pair(&self.id).await.map_err(failed)
    }

    /// The user confirmed the SAS on this side.
    fn confirm_pair(&self) -> zbus::fdo::Result<()> {
        self.core.confirm_pair(&self.id).map_err(failed)
    }

    /// The user rejected the SAS.
    fn reject_pair(&self) -> zbus::fdo::Result<()> {
        self.core.reject_pair(&self.id).map_err(failed)
    }

    /// Remove the trusted record (and tell the peer).
    fn unpair(&self) -> zbus::fdo::Result<()> {
        self.core.unpair(&self.id).map_err(failed)
    }

    /// Dial known addresses now.
    fn connect(&self) -> zbus::fdo::Result<()> {
        self.core.connect(&self.id).map_err(failed)
    }

    /// Close the session.
    fn disconnect(&self) -> zbus::fdo::Result<()> {
        self.core.disconnect(&self.id).map_err(failed)
    }

    /// Currently visible notifications (blocked packages omitted).
    fn get_notifications(&self) -> Vec<HashMap<String, OwnedValue>> {
        let cfg = self.config.get();
        let mut list: Vec<Notification> = self
            .core
            .notifications(&self.id)
            .into_iter()
            .filter(|n| !cfg.is_blocked(&self.id, &n.posted.package))
            .collect();
        list.sort_by(|a, b| b.posted.when_ms.cmp(&a.posted.when_ms));
        list.iter().map(notification_dict).collect()
    }

    /// `index = -1` opens the notification on the phone; `reply_text` is used by remote-input actions.
    fn activate_notification(
        &self,
        key: String,
        index: i32,
        reply_text: String,
    ) -> zbus::fdo::Result<()> {
        self.core
            .activate_notification(&self.id, &key, index, &reply_text)
            .map_err(failed)
    }

    /// Dismiss on the phone.
    fn dismiss_notification(&self, key: String) -> zbus::fdo::Result<()> {
        self.core
            .dismiss_notification(&self.id, &key)
            .map_err(failed)
    }

    /// Package → enabled, for every package seen or blocked.
    fn get_app_notification_settings(&self) -> HashMap<String, bool> {
        let cfg = self.config.get();
        let mut out: HashMap<String, bool> = HashMap::new();
        if let Ok(p) = self.packages.lock() {
            if let Some(set) = p.get(&self.id) {
                for pkg in set {
                    out.insert(pkg.clone(), !cfg.is_blocked(&self.id, pkg));
                }
            }
        }
        if let Some(dc) = cfg.devices.get(&self.id) {
            for pkg in &dc.blocked_packages {
                out.insert(pkg.clone(), false);
            }
        }
        out
    }

    /// Enable or block notifications from a package.
    fn set_app_notifications_enabled(&self, package: String, enabled: bool) {
        let id = self.id.clone();
        self.config.update(|c| {
            let dc = c.devices.entry(id).or_default();
            dc.blocked_packages.retain(|p| p != &package);
            if !enabled {
                dc.blocked_packages.push(package);
            }
        });
    }

    #[zbus(signal)]
    async fn notification_posted(
        emitter: &SignalEmitter<'_>,
        notification: HashMap<String, OwnedValue>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn notification_removed(emitter: &SignalEmitter<'_>, key: String) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn reply_requested(emitter: &SignalEmitter<'_>, key: String) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn pairing_finished(
        emitter: &SignalEmitter<'_>,
        success: bool,
        reason: String,
    ) -> zbus::Result<()>;
}
