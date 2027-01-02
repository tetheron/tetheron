// SPDX-License-Identifier: GPL-3.0-or-later
//! `/org/tether/Devices/<id>` — `org.tether.Device1` (docs/reference/dbus-api.md).

use std::collections::HashMap;
use std::sync::Arc;

use tether_core::{Core, Device, Notification};
use zbus::object_server::SignalEmitter;
use zbus::OwnedVariant;

use super::dicts::{contact_dict, put, Dict};
use super::{dbus_string, dbus_text, BusSignalArg, KnownPackages, TetherError};
use crate::config::ConfigStore;
use crate::features::calls::DialError;
use crate::features::misc::{dnd_filter_str, sim_tuples};
use crate::features::{lock, DeviceState, Features};

/// Per-device interface implementation.
pub struct DeviceIface {
    core: Core,
    id: String,
    config: Arc<ConfigStore>,
    packages: KnownPackages,
    features: Arc<Features>,
}

impl DeviceIface {
    /// New device object.
    pub fn new(
        core: Core,
        id: String,
        config: Arc<ConfigStore>,
        packages: KnownPackages,
        features: Arc<Features>,
    ) -> Self {
        Self {
            core,
            id,
            config,
            packages,
            features,
        }
    }

    fn dev(&self) -> Option<Device> {
        self.core.device(&self.id)
    }

    /// Feature state (opens the cache on first use).
    fn state(&self) -> zbus::fdo::Result<Arc<DeviceState>> {
        self.features.device(&self.id).map_err(failed)
    }

    /// Feature state for the Milestone 4 methods (`org.tether.Error.*`).
    fn enhance_state(&self) -> Result<Arc<DeviceState>, TetherError> {
        self.features
            .device(&self.id)
            .map_err(|e| TetherError::Failed(dbus_string(e.to_string())))
    }

    /// Feature state only if already open (property getters must stay cheap).
    fn state_if_open(&self) -> Option<Arc<DeviceState>> {
        self.features.device_if_open(&self.id)
    }
}

/// `Dial` keeps `org.freedesktop.DBus.Error.Failed` for what it always
/// failed with and adds `org.tether.Error.ChooseSim` and `.UnknownSim`.
impl zbus::DBusError for DialError {
    fn create_reply(&self, call: &zbus::message::Header<'_>) -> zbus::Result<zbus::Message> {
        zbus::Message::error(call, self.name()).build(&(dbus_text(self.message()).as_ref(),))
    }

    fn name(&self) -> zbus::names::ErrorName<'_> {
        zbus::names::ErrorName::from_static_str_unchecked(match self {
            DialError::ChooseSim(_) => "org.tether.Error.ChooseSim",
            DialError::UnknownSim(_) => "org.tether.Error.UnknownSim",
            DialError::Failed(_) => "org.freedesktop.DBus.Error.Failed",
        })
    }

    fn description(&self) -> Option<&str> {
        Some(self.message())
    }
}

fn failed(e: impl std::fmt::Display) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(dbus_string(e.to_string()))
}

fn path_string(p: &Option<std::path::PathBuf>) -> String {
    p.as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Convert a notification to the `a{sv}` dict described in docs/reference/dbus-api.md.
pub fn notification_dict(n: &Notification) -> HashMap<String, OwnedVariant> {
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
    // ----- identity and connection -----------------------------------------

    #[zbus(property)]
    fn id(&self) -> String {
        self.id.clone()
    }

    #[zbus(property)]
    fn name(&self) -> String {
        self.dev().map(|d| dbus_string(d.name)).unwrap_or_default()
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
            .map(|i| dbus_string(i.model))
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn manufacturer(&self) -> String {
        self.dev()
            .and_then(|d| d.info)
            .map(|i| dbus_string(i.manufacturer))
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn os_version(&self) -> String {
        self.dev()
            .and_then(|d| d.info)
            .map(|i| dbus_string(i.os_version))
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn capabilities(&self) -> Vec<String> {
        self.dev()
            .map(|d| d.capabilities.into_iter().map(dbus_string).collect())
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn last_seen(&self) -> u64 {
        self.dev().map(|d| d.last_seen).unwrap_or(0)
    }

    /// Auto-reconnect paused after a Disconnect from either side (ADR-0012).
    #[zbus(property)]
    fn held(&self) -> bool {
        self.dev().is_some_and(|d| d.held)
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

    /// Dial known addresses now (clears a hold).
    fn connect(&self) -> zbus::fdo::Result<()> {
        self.core.connect(&self.id).map_err(failed)
    }

    /// Send `Disconnect{hold_seconds = 0}`, close and hold.
    fn disconnect(&self) -> zbus::fdo::Result<()> {
        self.core.disconnect(&self.id).map_err(failed)
    }

    // ----- notifications ---------------------------------------------------

    /// Currently visible notifications (blocked packages omitted).
    fn get_notifications(&self) -> Vec<HashMap<String, OwnedVariant>> {
        let cfg = self.config.get();
        let mut list: Vec<Notification> = self
            .core
            .notifications(&self.id)
            .into_iter()
            .filter(|n| !cfg.is_blocked(&self.id, &n.posted.package))
            .collect();
        list.sort_by_key(|a| std::cmp::Reverse(a.posted.when_ms));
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
                    out.insert(dbus_text(pkg).into_owned(), !cfg.is_blocked(&self.id, pkg));
                }
            }
        }
        if let Some(dc) = cfg.devices.get(&self.id) {
            for pkg in &dc.blocked_packages {
                out.insert(dbus_text(pkg).into_owned(), false);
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

    // ----- messages --------------------------------------------------------

    /// Conversations newest first; `limit = 0` = all.
    fn get_conversations(&self, limit: u32, offset: u32) -> zbus::fdo::Result<Vec<Dict>> {
        let st = self.state()?;
        Ok(self.features.conversations(&st, limit, offset))
    }

    /// Messages of a thread newest first; `before_ms = 0` = newest page.
    fn get_messages(
        &self,
        thread_id: String,
        before_ms: u64,
        limit: u32,
    ) -> zbus::fdo::Result<Vec<Dict>> {
        let st = self.state()?;
        Ok(self.features.messages(&st, &thread_id, before_ms, limit))
    }

    /// One message (empty dict when unknown).
    fn get_message(&self, message_id: String) -> zbus::fdo::Result<Dict> {
        let st = self.state()?;
        Ok(self.features.message(&st, &message_id))
    }

    /// Send an SMS/MMS; the result arrives as `MessageSendResult`.
    async fn send_message(
        &self,
        addresses: Vec<String>,
        body: String,
        sub_id: i32,
        attachment_paths: Vec<String>,
    ) -> zbus::fdo::Result<String> {
        let st = self.state()?;
        self.features
            .send_message(&st, addresses, body, sub_id, attachment_paths)
            .await
            .map_err(failed)
    }

    /// Desktop-local read state.
    async fn mark_thread_read(&self, thread_id: String) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .mark_thread_read(&st, &thread_id)
            .await
            .map_err(failed)
    }

    /// Cached attachment path, or `""` and later `AttachmentReady`.
    async fn request_attachment(&self, part_id: String) -> zbus::fdo::Result<String> {
        let st = self.state()?;
        self.features
            .request_attachment(&st, &part_id)
            .await
            .map(dbus_string)
            .map_err(failed)
    }

    /// Force a `ConversationsRequest` now.
    async fn refresh_messages(&self) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        if !self.features.active(&self.id, "messages") {
            return Err(failed(
                "device is not connected or does not support messages",
            ));
        }
        self.features.start_messages_sync(&st).await;
        Ok(())
    }

    /// Body search.
    fn search_messages(&self, query: String, limit: u32) -> zbus::fdo::Result<Vec<Dict>> {
        let st = self.state()?;
        Ok(self.features.search_messages(&st, &query, limit))
    }

    // ----- contacts --------------------------------------------------------

    /// All cached contacts sorted by display name.
    fn get_contacts(&self) -> zbus::fdo::Result<Vec<Dict>> {
        let st = self.state()?;
        Ok(self
            .features
            .contacts(&st)
            .iter()
            .map(contact_dict)
            .collect())
    }

    /// Contact for a phone number or email (empty dict if none).
    fn lookup_contact(&self, address: String) -> zbus::fdo::Result<Dict> {
        let st = self.state()?;
        Ok(self
            .features
            .lookup_contact(&st, &address)
            .map(|c| contact_dict(&c))
            .unwrap_or_default())
    }

    /// Re-request contacts now.
    async fn refresh_contacts(&self) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        if !self.features.active(&self.id, "contacts") {
            return Err(failed(
                "device is not connected or does not support contacts",
            ));
        }
        lock(&st.contacts).syncing = false;
        self.features.start_contacts_sync(&st).await;
        Ok(())
    }

    // ----- media and volume ------------------------------------------------

    /// Media sessions, first = active.
    fn get_media_sessions(&self) -> Vec<Dict> {
        self.state_if_open()
            .map(|st| self.features.media_sessions(&st))
            .unwrap_or_default()
    }

    /// `action` ∈ `play|pause|toggle|next|prev|stop|seek`.
    fn media_command(
        &self,
        session_id: String,
        action: String,
        position_ms: u64,
    ) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .media_command(&st, &session_id, &action, position_ms)
            .map_err(failed)
    }

    /// `(stream, level, max, muted)`.
    fn get_volumes(&self) -> Vec<(String, u32, u32, bool)> {
        self.state_if_open()
            .map(|st| self.features.volumes(&st).for_bus())
            .unwrap_or_default()
    }

    /// Set a stream's level.
    fn set_volume(&self, stream: String, level: u32) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .set_volume(&st, &stream, level)
            .map_err(failed)
    }

    // ----- status and controls --------------------------------------------

    #[zbus(property)]
    fn dnd_filter(&self) -> String {
        self.state_if_open()
            .and_then(|st| {
                lock(&st.misc)
                    .dnd
                    .as_ref()
                    .map(|d| dnd_filter_str(d.filter))
            })
            .unwrap_or("unknown")
            .to_string()
    }

    #[zbus(property)]
    fn dnd_can_change(&self) -> bool {
        self.state_if_open()
            .is_some_and(|st| lock(&st.misc).dnd.as_ref().is_some_and(|d| d.can_change))
    }

    #[zbus(property)]
    fn sims(&self) -> Vec<(i32, String, String, u32, bool)> {
        self.state_if_open()
            .map(|st| {
                sim_tuples(&lock(&st.misc).connectivity)
                    .into_iter()
                    .map(|(id, name, number, slot, default)| {
                        (id, dbus_string(name), dbus_string(number), slot, default)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn wifi_ssid(&self) -> String {
        self.state_if_open()
            .and_then(|st| {
                lock(&st.misc)
                    .connectivity
                    .as_ref()
                    .map(|c| dbus_text(&c.wifi_ssid).into_owned())
            })
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn wifi_level(&self) -> i32 {
        self.state_if_open()
            .and_then(|st| {
                lock(&st.misc)
                    .connectivity
                    .as_ref()
                    .map(|c| c.wifi_level.clamp(-1, 4))
            })
            .unwrap_or(-1)
    }

    #[zbus(property)]
    fn airplane_mode(&self) -> bool {
        self.state_if_open().is_some_and(|st| {
            lock(&st.misc)
                .connectivity
                .as_ref()
                .is_some_and(|c| c.airplane_mode)
        })
    }

    #[zbus(property)]
    fn ringing(&self) -> bool {
        self.state_if_open()
            .is_some_and(|st| lock(&st.misc).ringing)
    }

    #[zbus(property)]
    fn last_clipboard(&self) -> String {
        self.state_if_open()
            .map(|st| dbus_text(&lock(&st.misc).last_clipboard).into_owned())
            .unwrap_or_default()
    }

    /// `filter` ∈ `all|priority|alarms|none`.
    fn set_dnd(&self, filter: String) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features.set_dnd(&st, &filter).map_err(failed)
    }

    /// Find my phone.
    async fn ring_phone(&self, start: bool) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features.ring_phone(&st, start).await.map_err(failed)
    }

    /// Send text to the phone's clipboard.
    fn send_clipboard(&self, text: String) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features.send_clipboard(&st, &text).map_err(failed)
    }

    // ----- files -----------------------------------------------------------

    /// Offer files; returns the transfer id.
    async fn send_files(&self, paths: Vec<String>) -> zbus::fdo::Result<String> {
        let st = self.state()?;
        self.features.send_files(&st, paths).await.map_err(failed)
    }

    /// Cancel a transfer in either direction.
    async fn cancel_transfer(&self, transfer_id: String) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .cancel_transfer(&st, &transfer_id)
            .await
            .map_err(failed)
    }

    /// Active and recently finished transfers (last 20).
    fn get_transfers(&self) -> zbus::fdo::Result<Vec<Dict>> {
        let st = self.state()?;
        Ok(self.features.transfers(&st))
    }

    // ----- photos ----------------------------------------------------------

    /// Items from the index (filled from the phone on demand).
    fn get_media_items(
        &self,
        kind: String,
        limit: u32,
        before_ms: u64,
        album: String,
    ) -> zbus::fdo::Result<(Vec<Dict>, bool)> {
        let st = self.state()?;
        Ok(self
            .features
            .media_items(&st, &kind, limit, before_ms, &album))
    }

    /// Cached thumbnail path or `""` and later `ThumbnailReady`.
    fn request_thumbnail(&self, id: String, max_px: u32) -> zbus::fdo::Result<String> {
        let st = self.state()?;
        self.features
            .request_thumbnail(&st, &id, max_px)
            .map(dbus_string)
            .map_err(failed)
    }

    /// Download the original into the daemon cache; `MediaFetched` carries the path.
    fn fetch_media(&self, id: String) -> zbus::fdo::Result<String> {
        let st = self.state()?;
        self.features.fetch_media(&st, &id).map_err(failed)
    }

    /// Write the originals of `ids` into `directory` (absolute; created
    /// when missing). Returns the job id; `MediaSaveProgress`,
    /// `MediaSaveItem` and `MediaSaveFinished` follow.
    fn save_media(&self, ids: Vec<String>, directory: String) -> zbus::fdo::Result<String> {
        let st = self.state()?;
        self.features
            .save_media(&st, ids, &directory)
            .map_err(failed)
    }

    /// Stop a save; files already written stay.
    fn cancel_media_save(&self, job: String) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features.cancel_media_save(&st, &job).map_err(failed)
    }

    /// Progress or result of a save: `job`, `directory`, `state`
    /// (`running`/`done`/`cancelled`), `total`, `done`, `failed`,
    /// `bytes_done`, `bytes_total`, `current`, `saved` `a(ss)` (id, path),
    /// `errors` `a(ss)` (id, reason). Empty for an unknown job.
    fn get_media_save(&self, job: String) -> zbus::fdo::Result<Dict> {
        let st = self.state()?;
        Ok(self.features.media_save(&st, &job))
    }

    /// Delete items on the phone; `MediaDeleted` follows (twice when confirmation is needed).
    fn delete_media(&self, ids: Vec<String>) -> zbus::fdo::Result<String> {
        let st = self.state()?;
        self.features.delete_media(&st, ids).map_err(failed)
    }

    /// Album names in the index.
    fn get_albums(&self) -> zbus::fdo::Result<Vec<String>> {
        let st = self.state()?;
        Ok(self
            .features
            .albums(&st)
            .into_iter()
            .map(dbus_string)
            .collect())
    }

    // ----- calls (M3) --------------------------------------------------------

    /// Current calls (no ended ones).
    #[zbus(property)]
    fn calls(&self) -> Vec<Dict> {
        self.state_if_open()
            .map(|st| self.features.call_dicts(&st))
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn can_control_calls(&self) -> bool {
        self.state_if_open()
            .is_some_and(|st| self.features.can_control_calls(&st))
    }

    #[zbus(property)]
    fn can_dial(&self) -> bool {
        self.state_if_open()
            .is_some_and(|st| self.features.can_dial(&st))
    }

    /// The phone's BlueZ address if known.
    #[zbus(property)]
    fn bt_address(&self) -> String {
        self.state_if_open()
            .map(|st| self.features.bt_address(&st))
            .unwrap_or_default()
    }

    /// `unavailable` / `off` / `unpaired` / `paired` / `connected`.
    #[zbus(property)]
    fn bt_state(&self) -> String {
        match self.state_if_open() {
            Some(st) => self.features.bt_state(&st).to_string(),
            None => {
                crate::bluetooth::bt_state(&self.features.ctx.bt.snapshot(), None, None).to_string()
            }
        }
    }

    /// `phone` / `pc` / `none`.
    #[zbus(property)]
    fn call_audio(&self) -> String {
        self.state_if_open()
            .map(|st| lock(&st.calls).audio.as_str())
            .unwrap_or("none")
            .to_string()
    }

    /// Unseen missed calls (desktop-local).
    #[zbus(property)]
    fn missed_calls(&self) -> u32 {
        self.state_if_open()
            .map(|st| self.features.missed_calls(&st))
            .unwrap_or(0)
    }

    /// Answer a ringing call (`""` = the ringing one).
    fn answer_call(&self, call_id: String) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .answer_call(&st, &call_id)
            .map(|_| ())
            .map_err(failed)
    }

    /// Decline a ringing call.
    fn reject_call(&self, call_id: String) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .reject_call(&st, &call_id)
            .map(|_| ())
            .map_err(failed)
    }

    /// End a call.
    fn hang_up_call(&self, call_id: String) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .hang_up_call(&st, &call_id)
            .map(|_| ())
            .map_err(failed)
    }

    /// Stop the ringing (phone and PC); the call keeps ringing silently.
    async fn silence_call(&self, call_id: String) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .silence_call(&st, &call_id)
            .await
            .map(|_| ())
            .map_err(failed)
    }

    /// Place a call; failures arrive as `CallCommandFailed(request_id, …)`.
    /// `org.tether.Error.ChooseSim` when the phone is known to have no
    /// default SIM for calls and `sub_id` is negative;
    /// `org.tether.Error.UnknownSim` when `sub_id` is not one of `Sims`.
    fn dial(&self, number: String, sub_id: i32) -> Result<String, DialError> {
        let st = self
            .features
            .device(&self.id)
            .map_err(|e| DialError::Failed(dbus_string(e.to_string())))?;
        self.features.dial(&st, &number, sub_id)
    }

    /// Phone microphone mute.
    fn set_call_muted(&self, call_id: String, muted: bool) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .set_call_muted(&st, &call_id, muted)
            .map(|_| ())
            .map_err(failed)
    }

    /// `target` ∈ `pc|phone|speaker`.
    async fn set_call_audio(&self, call_id: String, target: String) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .set_call_audio(&st, &call_id, &target)
            .await
            .map(|_| ())
            .map_err(failed)
    }

    /// Call log newest first; `before_ms = 0` = newest (exclusive bound otherwise).
    fn get_call_log(&self, before_ms: u64, limit: u32) -> zbus::fdo::Result<Vec<Dict>> {
        let st = self.state()?;
        Ok(self.features.call_log(&st, before_ms, limit))
    }

    /// Clear `MissedCalls`.
    async fn mark_calls_seen(&self) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features.mark_calls_seen(&st).await.map_err(failed)
    }

    /// Guided Bluetooth pairing; progress via `BluetoothPairing`.
    fn pair_bluetooth(&self) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features.pair_bluetooth(&st).map_err(failed)
    }

    /// Connect the paired phone (HFP).
    async fn connect_bluetooth(&self) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features.connect_bluetooth(&st).await.map_err(failed)
    }

    /// Disconnect the phone's Bluetooth link.
    async fn disconnect_bluetooth(&self) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        self.features
            .disconnect_bluetooth(&st)
            .await
            .map_err(failed)
    }

    // ----- enhanced tier (M4) ------------------------------------------------

    /// `unavailable` / `not_set_up` / `debugging_off` / `offline` /
    /// `unauthorized` / `starting` / `ready` / `error`.
    #[zbus(property)]
    fn enhanced_state(&self) -> String {
        self.features.enhance_published(&self.id).state.to_string()
    }

    /// Human-readable reason for `error`, `unauthorized`, `debugging_off`, ...
    #[zbus(property)]
    fn enhanced_detail(&self) -> String {
        dbus_string(self.features.enhance_published(&self.id).detail)
    }

    /// `ShellHello.abilities` while `ready`.
    #[zbus(property)]
    fn enhanced_abilities(&self) -> Vec<String> {
        self.features
            .enhance_published(&self.id)
            .abilities
            .into_iter()
            .map(dbus_string)
            .collect()
    }

    /// Linked adb serial, empty if none.
    #[zbus(property)]
    fn adb_serial(&self) -> String {
        dbus_string(self.features.enhance_published(&self.id).serial)
    }

    /// `usb`, `wifi` or empty.
    #[zbus(property)]
    fn adb_transport(&self) -> String {
        self.features
            .enhance_published(&self.id)
            .transport
            .to_string()
    }

    /// The app can switch Wireless debugging on.
    #[zbus(property)]
    fn can_rearm_adb(&self) -> bool {
        self.features.enhance_published(&self.id).can_rearm
    }

    /// Running mirrors: `id`, `kind`, `package`, `screen_off`.
    #[zbus(property)]
    fn mirrors(&self) -> Vec<Dict> {
        self.state_if_open()
            .map(|st| self.features.mirror_dicts(&st))
            .unwrap_or_default()
    }

    /// Link a connected, authorised adb device to this phone and start the helper.
    async fn set_up_enhanced(&self) -> Result<(), TetherError> {
        let st = self.enhance_state()?;
        Ok(self.features.set_up_enhanced(&st).await?)
    }

    /// Stop and start the shell helper.
    async fn restart_helper(&self) -> Result<(), TetherError> {
        let st = self.enhance_state()?;
        Ok(self.features.restart_helper(&st).await?)
    }

    /// Ask the app to switch Wireless debugging on (needs `CanRearmAdb`).
    fn enable_wireless_debugging(&self) -> Result<(), TetherError> {
        let st = self.enhance_state()?;
        Ok(self.features.enable_wireless_debugging(&st)?)
    }

    /// Start mirroring: the mirror id and the mirror connection as a Unix fd.
    async fn start_mirror(
        &self,
        options: HashMap<String, OwnedVariant>,
    ) -> Result<(String, zbus::OwnedFd), TetherError> {
        let st = self.enhance_state()?;
        let (id, fd) = self.features.start_mirror(&st, &options).await?;
        Ok((id, fd.into()))
    }

    /// Change a running mirror.
    async fn configure_mirror(
        &self,
        id: String,
        options: HashMap<String, OwnedVariant>,
    ) -> Result<(), TetherError> {
        let st = self.enhance_state()?;
        Ok(self.features.configure_mirror(&st, &id, &options).await?)
    }

    /// Stop a mirror (closing the fd has the same effect).
    fn stop_mirror(&self, id: String) -> Result<(), TetherError> {
        let st = self.enhance_state()?;
        Ok(self.features.stop_mirror(&st, &id)?)
    }

    /// Name, granted, detail for every grant item.
    async fn get_grants(&self) -> Result<Vec<(String, bool, String)>, TetherError> {
        let st = self.enhance_state()?;
        Ok(self
            .features
            .grants(&st, Vec::new(), false)
            .await?
            .into_iter()
            .map(|(name, granted, detail)| (dbus_string(name), granted, dbus_string(detail)))
            .collect())
    }

    /// Apply grants (empty list = all) and report their state.
    async fn apply_grants(
        &self,
        items: Vec<String>,
    ) -> Result<Vec<(String, bool, String)>, TetherError> {
        let st = self.enhance_state()?;
        Ok(self
            .features
            .grants(&st, items, true)
            .await?
            .into_iter()
            .map(|(name, granted, detail)| (dbus_string(name), granted, dbus_string(detail)))
            .collect())
    }

    /// Phone panel on or off (outside a mirror).
    async fn set_screen_power(&self, on: bool) -> Result<(), TetherError> {
        let st = self.enhance_state()?;
        Ok(self.features.set_screen_power(&st, on).await?)
    }

    // ----- apps, app windows and phone audio (M4.2) -------------------------

    /// Launchable apps: `package`, `label`, `icon` (cached PNG path or
    /// empty), `system`. Served from the cache while the phone is away.
    fn get_apps(&self) -> Result<Vec<Dict>, TetherError> {
        let st = self.enhance_state()?;
        Ok(self.features.app_dicts(&st))
    }

    /// Launch an app on the phone's main display.
    async fn start_app(&self, package: String) -> Result<(), TetherError> {
        let st = self.enhance_state()?;
        Ok(self.features.start_app(&st, &package).await?)
    }

    /// Play the phone's audio on this PC.
    #[zbus(property)]
    fn phone_audio(&self) -> bool {
        self.features.phone_audio_enabled(&self.id)
    }

    #[zbus(property)]
    async fn set_phone_audio(&self, on: bool) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        // The capture start can take seconds; the property changes at once.
        let features = self.features.clone();
        let id = self.id.clone();
        self.config
            .update(|c| c.devices.entry(id).or_default().phone_audio = on);
        tokio::spawn(async move { features.set_phone_audio(&st, on).await });
        Ok(())
    }

    /// `off` / `starting` / `playing` / `unsupported` / `error`.
    #[zbus(property)]
    fn phone_audio_state(&self) -> String {
        self.features.phone_audio_published(&self.id).0.to_string()
    }

    /// Reason for `error`/`unsupported`; the source while `playing`.
    #[zbus(property)]
    fn phone_audio_detail(&self) -> String {
        dbus_string(self.features.phone_audio_published(&self.id).1)
    }

    // ----- phone as webcam (M4.3) -------------------------------------------

    /// Use this phone's camera as the PC's webcam.
    #[zbus(property)]
    fn webcam(&self) -> bool {
        self.features.webcam_enabled(&self.id)
    }

    #[zbus(property)]
    async fn set_webcam(&self, on: bool) -> zbus::fdo::Result<()> {
        let st = self.state()?;
        // `busy` while another phone owns the webcam; the capture itself
        // starts in the background.
        self.features.set_webcam(&st, on).map_err(failed)
    }

    /// `off` / `starting` / `streaming` / `unsupported` / `error`.
    #[zbus(property)]
    fn webcam_state(&self) -> String {
        self.features.webcam_published(&self.id).0.to_string()
    }

    /// Reason for `error`/`unsupported`, or why nothing is streaming.
    #[zbus(property)]
    fn webcam_detail(&self) -> String {
        dbus_string(self.features.webcam_published(&self.id).1)
    }

    /// While `streaming`: what the phone sends and what the device shows.
    #[zbus(property)]
    fn webcam_info(&self) -> Dict {
        self.features.webcam_info(&self.id)
    }

    /// The phone's cameras (cached while the helper is away).
    #[zbus(property)]
    fn cameras(&self) -> Vec<Dict> {
        self.features.webcam_cameras(&self.id)
    }

    /// `camera`, `rotation`, `flip`, `torch`, `zoom`.
    #[zbus(property)]
    fn webcam_settings(&self) -> Dict {
        self.features.webcam_settings(&self.id)
    }

    /// Change any of the `WebcamSettings` keys.
    async fn configure_webcam(
        &self,
        settings: HashMap<String, OwnedVariant>,
    ) -> Result<(), TetherError> {
        let st = self.enhance_state()?;
        Ok(self.features.configure_webcam(&st, &settings).await?)
    }

    // ----- signals ---------------------------------------------------------

    /// The app list or an icon path changed; call `GetApps()` again.
    #[zbus(signal)]
    async fn apps_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn mirror_ended(
        emitter: &SignalEmitter<'_>,
        id: String,
        reason: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn notification_posted(
        emitter: &SignalEmitter<'_>,
        notification: HashMap<String, OwnedVariant>,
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

    #[zbus(signal)]
    async fn conversations_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn message_added(emitter: &SignalEmitter<'_>, message: Dict) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn message_removed(emitter: &SignalEmitter<'_>, message_id: String) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn message_send_result(
        emitter: &SignalEmitter<'_>,
        request_id: String,
        ok: bool,
        error: String,
        message_id: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn attachment_ready(
        emitter: &SignalEmitter<'_>,
        part_id: String,
        path: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn contacts_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn media_sessions_changed(
        emitter: &SignalEmitter<'_>,
        sessions: Vec<Dict>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn volumes_changed(
        emitter: &SignalEmitter<'_>,
        volumes: Vec<(String, u32, u32, bool)>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn clipboard_received(emitter: &SignalEmitter<'_>, text: String) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn share_received(
        emitter: &SignalEmitter<'_>,
        text: String,
        url: String,
        open: bool,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn transfer_updated(emitter: &SignalEmitter<'_>, transfer: Dict) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn file_received(emitter: &SignalEmitter<'_>, path: String) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn media_items_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn thumbnail_ready(
        emitter: &SignalEmitter<'_>,
        id: String,
        path: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn media_fetched(
        emitter: &SignalEmitter<'_>,
        request_id: String,
        id: String,
        path: String,
    ) -> zbus::Result<()>;

    /// Why a `FetchMedia` failed; `MediaFetched` with an empty path follows.
    #[zbus(signal)]
    async fn media_fetch_failed(
        emitter: &SignalEmitter<'_>,
        request_id: String,
        id: String,
        error: String,
    ) -> zbus::Result<()>;

    /// At most five times a second per job, and once at its end.
    #[zbus(signal)]
    async fn media_save_progress(
        emitter: &SignalEmitter<'_>,
        job: String,
        done: u32,
        total: u32,
        failed: u32,
        bytes_done: u64,
        bytes_total: u64,
    ) -> zbus::Result<()>;

    /// One item of a save ended: `path` of the file, or `error`.
    #[zbus(signal)]
    async fn media_save_item(
        emitter: &SignalEmitter<'_>,
        job: String,
        id: String,
        path: String,
        error: String,
    ) -> zbus::Result<()>;

    /// `state` is `done` or `cancelled`.
    #[zbus(signal)]
    async fn media_save_finished(
        emitter: &SignalEmitter<'_>,
        job: String,
        state: String,
        saved: u32,
        failed: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn call_state_changed(emitter: &SignalEmitter<'_>, calls: Vec<Dict>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn call_command_failed(
        emitter: &SignalEmitter<'_>,
        request_id: String,
        error: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn incoming_call(emitter: &SignalEmitter<'_>, call: Dict) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn call_log_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn bluetooth_pairing(
        emitter: &SignalEmitter<'_>,
        stage: String,
        detail: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn media_deleted(
        emitter: &SignalEmitter<'_>,
        request_id: String,
        deleted: Vec<String>,
        failed: Vec<String>,
        needs_confirmation: bool,
    ) -> zbus::Result<()>;
}
