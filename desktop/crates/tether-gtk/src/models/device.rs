// SPDX-License-Identifier: GPL-3.0-or-later
//! `DeviceObject`: GObject wrapper around a [`DeviceSnapshot`] plus the
//! device's live notification list and, for Milestone 2, its conversations,
//! transfers, media sessions, volumes and contact cache, and for Milestone 3
//! its call state (in the snapshot) plus call/Bluetooth signals.
//!
//! Per-device backend events that widgets must react to immediately (new
//! message, attachment ready, thumbnail ready, …) are re-emitted as GObject
//! signals on this object so views can connect while they are alive and
//! disconnect in `dispose`.

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

use gtk::gio;
use gtk::glib;
use gtk::glib::subclass::prelude::*;
use gtk::glib::subclass::Signal;
use gtk::prelude::*;

use crate::backend::{
    BtState, Call, CallCaps, Contact, Conversation, DeviceKind, DeviceSnapshot, DndFilter,
    MediaSession, Message, MessageType, Notification, PairState, Transfer, Volume,
};
use crate::models::{BoxedMessage, ConversationObject, NotificationObject, TransferObject};
use crate::util;

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::DeviceObject)]
    pub struct DeviceObject {
        #[property(name = "id", get, type = String, member = id)]
        #[property(name = "name", get, type = String, member = name)]
        #[property(name = "paired", get, type = bool, member = paired)]
        #[property(name = "connected", get, type = bool, member = connected)]
        #[property(name = "reachable", get, type = bool, member = reachable)]
        #[property(name = "pairing-sas", get, type = String, member = pairing_sas)]
        #[property(name = "battery-level", get, type = i32, member = battery_level)]
        #[property(name = "battery-charging", get, type = bool, member = battery_charging)]
        #[property(name = "model", get, type = String, member = model)]
        #[property(name = "manufacturer", get, type = String, member = manufacturer)]
        #[property(name = "os-version", get, type = String, member = os_version)]
        #[property(name = "held", get, type = bool, member = held)]
        #[property(name = "dnd-can-change", get, type = bool, member = dnd_can_change)]
        #[property(name = "wifi-ssid", get, type = String, member = wifi_ssid)]
        #[property(name = "wifi-level", get, type = i32, member = wifi_level)]
        #[property(name = "airplane-mode", get, type = bool, member = airplane_mode)]
        #[property(name = "ringing", get, type = bool, member = ringing)]
        #[property(name = "last-clipboard", get, type = String, member = last_clipboard)]
        #[property(name = "missed-calls", get, type = u32, member = missed_calls)]
        #[property(name = "can-dial", get, type = bool, member = can_dial)]
        #[property(name = "can-control-calls", get, type = bool, member = can_control_calls)]
        #[property(name = "bt-address", get, type = String, member = bt_address)]
        #[property(name = "bt-state", get = Self::bt_state_name, type = String)]
        #[property(name = "call-audio", get = Self::call_audio_name, type = String)]
        #[property(name = "kind", get = Self::kind_name, type = String)]
        #[property(name = "pair-state", get = Self::pair_state_name, type = String)]
        #[property(name = "dnd-filter", get = Self::dnd_filter_name, type = String)]
        #[property(name = "icon-name", get = Self::icon_name, type = String)]
        #[property(name = "status-line", get = Self::status_line, type = String)]
        #[property(name = "battery-icon-name", get = Self::battery_icon_name, type = String)]
        pub snapshot: RefCell<DeviceSnapshot>,
        /// Total unread messages over all threads (desktop-local).
        #[property(name = "unread-messages", get)]
        pub unread_messages: Cell<u32>,
        /// `NotificationObject`s, newest first.
        pub notifications: gio::ListStore,
        /// `ConversationObject`s, newest first.
        pub conversations: gio::ListStore,
        /// `TransferObject`s, newest first.
        pub transfers: gio::ListStore,
        pub sessions: RefCell<Vec<MediaSession>>,
        pub volumes: RefCell<Vec<Volume>>,
        /// Contacts, once fetched (`None` = not loaded / invalidated).
        pub contacts: RefCell<Option<Vec<Contact>>>,
        /// Conversations were fetched at least once.
        pub conversations_loaded: Cell<bool>,
    }

    impl Default for DeviceObject {
        fn default() -> Self {
            Self {
                snapshot: RefCell::new(DeviceSnapshot {
                    battery_level: -1,
                    wifi_level: -1,
                    ..Default::default()
                }),
                unread_messages: Cell::new(0),
                notifications: gio::ListStore::new::<NotificationObject>(),
                conversations: gio::ListStore::new::<ConversationObject>(),
                transfers: gio::ListStore::new::<TransferObject>(),
                sessions: RefCell::new(Vec::new()),
                volumes: RefCell::new(Vec::new()),
                contacts: RefCell::new(None),
                conversations_loaded: Cell::new(false),
            }
        }
    }

    impl DeviceObject {
        fn kind_name(&self) -> String {
            self.snapshot.borrow().kind.as_str().to_owned()
        }
        fn pair_state_name(&self) -> String {
            self.snapshot.borrow().pair_state.as_str().to_owned()
        }
        fn dnd_filter_name(&self) -> String {
            self.snapshot.borrow().dnd_filter.as_str().to_owned()
        }
        fn bt_state_name(&self) -> String {
            self.snapshot.borrow().bt_state.as_str().to_owned()
        }
        fn call_audio_name(&self) -> String {
            self.snapshot.borrow().call_audio.as_str().to_owned()
        }
        fn icon_name(&self) -> String {
            self.snapshot.borrow().kind.icon_name().to_owned()
        }
        fn status_line(&self) -> String {
            util::status_line(&self.snapshot.borrow())
        }
        fn battery_icon_name(&self) -> String {
            let s = self.snapshot.borrow();
            util::battery_icon_name(s.battery_level, s.battery_charging).to_owned()
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DeviceObject {
        const NAME: &'static str = "TetherDeviceObject";
        type Type = super::DeviceObject;
    }

    #[glib::derived_properties]
    impl ObjectImpl for DeviceObject {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    Signal::builder("conversations-changed").build(),
                    Signal::builder("message-added")
                        .param_types([BoxedMessage::static_type()])
                        .build(),
                    Signal::builder("message-removed")
                        .param_types([String::static_type()])
                        .build(),
                    // request_id, ok, error, message_id
                    Signal::builder("send-result")
                        .param_types([
                            String::static_type(),
                            bool::static_type(),
                            String::static_type(),
                            String::static_type(),
                        ])
                        .build(),
                    // part_id, path
                    Signal::builder("attachment-ready")
                        .param_types([String::static_type(), String::static_type()])
                        .build(),
                    Signal::builder("contacts-changed").build(),
                    Signal::builder("media-sessions-changed").build(),
                    Signal::builder("volumes-changed").build(),
                    Signal::builder("clipboard-received")
                        .param_types([String::static_type()])
                        .build(),
                    Signal::builder("transfer-updated")
                        .param_types([TransferObject::static_type()])
                        .build(),
                    Signal::builder("file-received")
                        .param_types([String::static_type()])
                        .build(),
                    Signal::builder("media-items-changed").build(),
                    // id, path
                    Signal::builder("thumbnail-ready")
                        .param_types([String::static_type(), String::static_type()])
                        .build(),
                    // request_id, id, path
                    Signal::builder("media-fetched")
                        .param_types([
                            String::static_type(),
                            String::static_type(),
                            String::static_type(),
                        ])
                        .build(),
                    // request_id, deleted, failed, needs_confirmation
                    Signal::builder("media-deleted")
                        .param_types([
                            String::static_type(),
                            glib::StrV::static_type(),
                            glib::StrV::static_type(),
                            bool::static_type(),
                        ])
                        .build(),
                    // id, error (before the `media-fetched` with an empty path)
                    Signal::builder("media-fetch-failed")
                        .param_types([String::static_type(), String::static_type()])
                        .build(),
                    // `SaveMediaProgress` / `SaveMediaResult` in a BoxedAnyObject
                    Signal::builder("save-media-progress")
                        .param_types([glib::BoxedAnyObject::static_type()])
                        .build(),
                    Signal::builder("save-media-finished")
                        .param_types([glib::BoxedAnyObject::static_type()])
                        .build(),
                    // UI request: show this thread and focus the composer.
                    Signal::builder("open-thread")
                        .param_types([String::static_type()])
                        .build(),
                    // The `Calls` list changed (any field of any call).
                    Signal::builder("calls-changed").build(),
                    Signal::builder("call-log-changed").build(),
                    // stage, detail
                    Signal::builder("bluetooth-pairing")
                        .param_types([String::static_type(), String::static_type()])
                        .build(),
                    // request_id, error
                    Signal::builder("call-command-failed")
                        .param_types([String::static_type(), String::static_type()])
                        .build(),
                    // Any enhanced-tier property changed (state, detail,
                    // abilities, adb link, mirrors).
                    Signal::builder("enhanced-changed").build(),
                    // A webcam property of the device, or the machine's
                    // virtual camera state, changed.
                    Signal::builder("webcam-changed").build(),
                    // The app list or an icon changed; re-query.
                    Signal::builder("apps-changed").build(),
                    // The peer's capability list changed (it arrives after
                    // `connected`, with the paired session's `Hello`).
                    Signal::builder("capabilities-changed").build(),
                ]
            })
        }
    }
}

glib::wrapper! {
    pub struct DeviceObject(ObjectSubclass<imp::DeviceObject>);
}

impl DeviceObject {
    pub fn new(snapshot: DeviceSnapshot) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().snapshot.borrow_mut() = snapshot;
        obj
    }

    /// Current snapshot (cloned).
    pub fn snapshot(&self) -> DeviceSnapshot {
        self.imp().snapshot.borrow().clone()
    }

    pub fn kind_enum(&self) -> DeviceKind {
        self.imp().snapshot.borrow().kind
    }

    pub fn pair_state_enum(&self) -> PairState {
        self.imp().snapshot.borrow().pair_state
    }

    pub fn dnd_filter_enum(&self) -> DndFilter {
        self.imp().snapshot.borrow().dnd_filter
    }

    pub fn bt_state_enum(&self) -> BtState {
        self.imp().snapshot.borrow().bt_state
    }

    /// Current calls (from the `Calls` property / `CallStateChanged`).
    pub fn calls(&self) -> Vec<Call> {
        self.imp().snapshot.borrow().calls.clone()
    }

    /// Which call UI this device supports.
    pub fn call_caps(&self) -> CallCaps {
        CallCaps::of(&self.imp().snapshot.borrow())
    }

    /// Apply a `CallStateChanged` list.
    pub fn set_calls(&self, calls: Vec<Call>) {
        let mut snap = self.snapshot();
        snap.calls = calls;
        self.update(snap);
    }

    /// Does the peer advertise this capability (`messages`, `photos`, …)?
    pub fn has_capability(&self, cap: &str) -> bool {
        self.imp().snapshot.borrow().has_capability(cap)
    }

    /// Replace the snapshot and emit `notify` for every property that changed.
    pub fn update(&self, new: DeviceSnapshot) {
        let old = self.imp().snapshot.replace(new.clone());
        if old == new {
            return;
        }
        macro_rules! changed {
            ($field:ident, $notify:ident) => {
                if old.$field != new.$field {
                    self.$notify();
                }
            };
        }
        if old.capabilities != new.capabilities {
            self.emit_by_name::<()>("capabilities-changed", &[]);
        }
        changed!(id, notify_id);
        changed!(name, notify_name);
        changed!(paired, notify_paired);
        changed!(connected, notify_connected);
        changed!(reachable, notify_reachable);
        changed!(pairing_sas, notify_pairing_sas);
        changed!(battery_level, notify_battery_level);
        changed!(battery_charging, notify_battery_charging);
        changed!(model, notify_model);
        changed!(manufacturer, notify_manufacturer);
        changed!(os_version, notify_os_version);
        changed!(kind, notify_kind);
        changed!(pair_state, notify_pair_state);
        changed!(held, notify_held);
        changed!(dnd_filter, notify_dnd_filter);
        changed!(dnd_can_change, notify_dnd_can_change);
        changed!(wifi_ssid, notify_wifi_ssid);
        changed!(wifi_level, notify_wifi_level);
        changed!(airplane_mode, notify_airplane_mode);
        changed!(ringing, notify_ringing);
        changed!(last_clipboard, notify_last_clipboard);
        changed!(missed_calls, notify_missed_calls);
        changed!(can_dial, notify_can_dial);
        changed!(can_control_calls, notify_can_control_calls);
        changed!(bt_address, notify_bt_address);
        changed!(bt_state, notify_bt_state);
        changed!(call_audio, notify_call_audio);
        if old.calls != new.calls {
            self.emit_by_name::<()>("calls-changed", &[]);
        }
        if old.enhanced_state != new.enhanced_state
            || old.enhanced_detail != new.enhanced_detail
            || old.enhanced_abilities != new.enhanced_abilities
            || old.adb_serial != new.adb_serial
            || old.adb_transport != new.adb_transport
            || old.can_rearm_adb != new.can_rearm_adb
            || old.mirrors != new.mirrors
            || old.phone_audio != new.phone_audio
            || old.phone_audio_state != new.phone_audio_state
            || old.phone_audio_detail != new.phone_audio_detail
        {
            self.emit_by_name::<()>("enhanced-changed", &[]);
        }
        if old.webcam != new.webcam
            || old.webcam_state != new.webcam_state
            || old.webcam_detail != new.webcam_detail
            || old.webcam_info != new.webcam_info
            || old.cameras != new.cameras
            || old.webcam_settings != new.webcam_settings
        {
            self.emit_webcam_changed();
        }
        if old.kind != new.kind {
            self.notify_icon_name();
        }
        if old.battery_level != new.battery_level || old.battery_charging != new.battery_charging {
            self.notify_battery_icon_name();
        }
        // The SIM list has no property of its own; the pickers in the dialer
        // and the composer and the status chips follow `status-line`.
        if util::status_line(&old) != util::status_line(&new) || old.sims != new.sims {
            self.notify_status_line();
        }
    }

    // ---------------------------------------------------------------------
    // Notifications (M1)
    // ---------------------------------------------------------------------

    /// The device's notification list model (newest first).
    pub fn notifications(&self) -> &gio::ListStore {
        &self.imp().notifications
    }

    /// Replace the whole notification list.
    pub fn set_notifications(&self, mut list: Vec<Notification>) {
        list.sort_by_key(|a| std::cmp::Reverse(a.when_ms));
        let objs: Vec<NotificationObject> = list.into_iter().map(NotificationObject::new).collect();
        self.imp()
            .notifications
            .splice(0, self.imp().notifications.n_items(), &objs);
    }

    /// Insert or update one notification. Returns the object.
    pub fn upsert_notification(&self, n: Notification) -> NotificationObject {
        let store = &self.imp().notifications;
        if let Some(existing) = self.find_notification(&n.key) {
            existing.update(n);
            return existing;
        }
        let obj = NotificationObject::new(n);
        // Keep newest first.
        let when = obj.when_ms();
        let mut pos = 0;
        while pos < store.n_items() {
            let item = store
                .item(pos)
                .and_downcast::<NotificationObject>()
                .expect("store holds NotificationObject");
            if item.when_ms() <= when {
                break;
            }
            pos += 1;
        }
        store.insert(pos, &obj);
        obj
    }

    pub fn remove_notification(&self, key: &str) {
        let store = &self.imp().notifications;
        for i in 0..store.n_items() {
            let item = store
                .item(i)
                .and_downcast::<NotificationObject>()
                .expect("store holds NotificationObject");
            if item.key() == key {
                store.remove(i);
                return;
            }
        }
    }

    pub fn find_notification(&self, key: &str) -> Option<NotificationObject> {
        let store = &self.imp().notifications;
        (0..store.n_items())
            .filter_map(|i| store.item(i).and_downcast::<NotificationObject>())
            .find(|n| n.key() == key)
    }

    pub fn clear_notifications(&self) {
        self.imp().notifications.remove_all();
    }

    // ---------------------------------------------------------------------
    // Conversations
    // ---------------------------------------------------------------------

    /// The device's thread list model (newest first).
    pub fn conversations(&self) -> &gio::ListStore {
        &self.imp().conversations
    }

    pub fn conversations_loaded(&self) -> bool {
        self.imp().conversations_loaded.get()
    }

    pub fn find_conversation(&self, thread_id: &str) -> Option<ConversationObject> {
        let store = &self.imp().conversations;
        (0..store.n_items())
            .filter_map(|i| store.item(i).and_downcast::<ConversationObject>())
            .find(|c| c.thread_id() == thread_id)
    }

    /// Find the thread whose recipients equal `addresses` (digits compared).
    pub fn find_conversation_by_addresses(
        &self,
        addresses: &[String],
    ) -> Option<ConversationObject> {
        let mut want: Vec<String> = addresses
            .iter()
            .map(|a| util::normalize_address(a))
            .collect();
        want.sort();
        want.dedup();
        if want.is_empty() {
            return None;
        }
        let store = &self.imp().conversations;
        (0..store.n_items())
            .filter_map(|i| store.item(i).and_downcast::<ConversationObject>())
            .find(|c| {
                let mut have: Vec<String> = c
                    .addresses()
                    .iter()
                    .map(|a| util::normalize_address(a))
                    .collect();
                have.sort();
                have.dedup();
                have == want
            })
    }

    /// Replace the thread list, keeping existing objects (and therefore the
    /// selected row) where the thread id is unchanged. Items move rather than
    /// being recreated so the list box does not flicker.
    pub fn set_conversations(&self, mut list: Vec<Conversation>) {
        list.sort_by_key(|a| std::cmp::Reverse(a.date_ms));
        let store = &self.imp().conversations;
        // Drop threads that no longer exist.
        let keep: std::collections::HashSet<&str> =
            list.iter().map(|c| c.thread_id.as_str()).collect();
        let mut i = 0;
        while i < store.n_items() {
            let item = store
                .item(i)
                .and_downcast::<ConversationObject>()
                .expect("store holds ConversationObject");
            if keep.contains(item.thread_id().as_str()) {
                i += 1;
            } else {
                store.remove(i);
            }
        }
        // Upsert in order.
        for (target, conv) in list.into_iter().enumerate() {
            let target = target as u32;
            let existing = (0..store.n_items()).find(|j| {
                store
                    .item(*j)
                    .and_downcast::<ConversationObject>()
                    .is_some_and(|c| c.thread_id() == conv.thread_id)
            });
            match existing {
                Some(j) => {
                    let obj = store
                        .item(j)
                        .and_downcast::<ConversationObject>()
                        .expect("store holds ConversationObject");
                    obj.update(conv);
                    if j != target {
                        store.remove(j);
                        store.insert(target.min(store.n_items()), &obj);
                    }
                }
                None => {
                    store.insert(target.min(store.n_items()), &ConversationObject::new(conv));
                }
            }
        }
        self.imp().conversations_loaded.set(true);
        self.recount_unread();
    }

    /// Apply a `MessageAdded` to the thread list: snippet, date, unread count
    /// and position. Returns `false` when the thread is unknown (the caller
    /// should re-fetch conversations).
    pub fn apply_message(&self, m: &Message, thread_is_open: bool) -> bool {
        let Some(obj) = self.find_conversation(&m.thread_id) else {
            return false;
        };
        let mut c = obj.conversation();
        if m.date_ms >= c.date_ms {
            c.date_ms = m.date_ms;
            c.snippet = util::snippet_for(m);
        }
        if m.kind == MessageType::Inbox && !m.read && !thread_is_open {
            c.unread_count += 1;
        }
        obj.update(c);
        self.resort_conversation(&obj);
        self.recount_unread();
        true
    }

    /// Desktop-local: the thread was viewed.
    pub fn mark_thread_read_local(&self, thread_id: &str) {
        if let Some(obj) = self.find_conversation(thread_id) {
            obj.set_unread_count(0);
            self.recount_unread();
        }
    }

    fn resort_conversation(&self, obj: &ConversationObject) {
        let store = &self.imp().conversations;
        let Some(current) = (0..store.n_items()).find(|i| {
            store
                .item(*i)
                .and_downcast::<ConversationObject>()
                .is_some_and(|c| c == *obj)
        }) else {
            return;
        };
        let date = obj.date_ms();
        let target = (0..store.n_items())
            .filter(|i| *i != current)
            .map(|i| {
                store
                    .item(i)
                    .and_downcast::<ConversationObject>()
                    .map(|c| c.date_ms())
                    .unwrap_or(0)
            })
            .take_while(|d| *d > date)
            .count() as u32;
        if target != current {
            store.remove(current);
            store.insert(target.min(store.n_items()), obj);
        }
    }

    fn recount_unread(&self) {
        let store = &self.imp().conversations;
        let total: u32 = (0..store.n_items())
            .filter_map(|i| store.item(i).and_downcast::<ConversationObject>())
            .map(|c| c.unread_count())
            .sum();
        if self.imp().unread_messages.replace(total) != total {
            self.notify_unread_messages();
        }
    }

    // ---------------------------------------------------------------------
    // Transfers
    // ---------------------------------------------------------------------

    /// The device's transfer list model (newest first).
    pub fn transfers(&self) -> &gio::ListStore {
        &self.imp().transfers
    }

    pub fn set_transfers(&self, mut list: Vec<Transfer>) {
        list.sort_by_key(|a| std::cmp::Reverse(a.started_ms));
        let objs: Vec<TransferObject> = list.into_iter().map(TransferObject::new).collect();
        let store = &self.imp().transfers;
        store.splice(0, store.n_items(), &objs);
    }

    /// Insert or update one transfer; returns the object.
    pub fn upsert_transfer(&self, t: Transfer) -> TransferObject {
        let store = &self.imp().transfers;
        let existing = (0..store.n_items())
            .filter_map(|i| store.item(i).and_downcast::<TransferObject>())
            .find(|o| o.transfer_id() == t.transfer_id);
        match existing {
            Some(obj) => {
                obj.update(t);
                obj
            }
            None => {
                let obj = TransferObject::new(t);
                let started = obj.started_ms();
                let pos = (0..store.n_items())
                    .filter_map(|i| store.item(i).and_downcast::<TransferObject>())
                    .take_while(|o| o.started_ms() > started)
                    .count() as u32;
                store.insert(pos, &obj);
                // Keep the list bounded like the daemon's "last 20".
                while store.n_items() > 40 {
                    store.remove(store.n_items() - 1);
                }
                obj
            }
        }
    }

    // ---------------------------------------------------------------------
    // Media, volumes, contacts
    // ---------------------------------------------------------------------

    pub fn media_sessions(&self) -> Vec<MediaSession> {
        self.imp().sessions.borrow().clone()
    }

    pub fn set_media_sessions(&self, sessions: Vec<MediaSession>) {
        *self.imp().sessions.borrow_mut() = sessions;
        self.emit_by_name::<()>("media-sessions-changed", &[]);
    }

    pub fn volumes(&self) -> Vec<Volume> {
        self.imp().volumes.borrow().clone()
    }

    pub fn set_volumes(&self, volumes: Vec<Volume>) {
        *self.imp().volumes.borrow_mut() = volumes;
        self.emit_by_name::<()>("volumes-changed", &[]);
    }

    /// Cached contacts, if fetched.
    pub fn contacts(&self) -> Option<Vec<Contact>> {
        self.imp().contacts.borrow().clone()
    }

    pub fn set_contacts(&self, contacts: Vec<Contact>) {
        *self.imp().contacts.borrow_mut() = Some(contacts);
    }

    /// Drop the contact cache (on `ContactsChanged`).
    pub fn invalidate_contacts(&self) {
        *self.imp().contacts.borrow_mut() = None;
        self.emit_by_name::<()>("contacts-changed", &[]);
    }

    // ---------------------------------------------------------------------
    // Signal emission (called by the application's event loop)
    // ---------------------------------------------------------------------

    pub fn emit_conversations_changed(&self) {
        self.emit_by_name::<()>("conversations-changed", &[]);
    }

    pub fn emit_message_added(&self, m: &Message) {
        self.emit_by_name::<()>("message-added", &[&BoxedMessage(m.clone())]);
    }

    pub fn emit_message_removed(&self, id: &str) {
        self.emit_by_name::<()>("message-removed", &[&id]);
    }

    pub fn emit_send_result(&self, request_id: &str, ok: bool, error: &str, message_id: &str) {
        self.emit_by_name::<()>("send-result", &[&request_id, &ok, &error, &message_id]);
    }

    pub fn emit_attachment_ready(&self, part_id: &str, path: &str) {
        self.emit_by_name::<()>("attachment-ready", &[&part_id, &path]);
    }

    pub fn emit_clipboard_received(&self, text: &str) {
        self.emit_by_name::<()>("clipboard-received", &[&text]);
    }

    pub fn emit_transfer_updated(&self, t: &TransferObject) {
        self.emit_by_name::<()>("transfer-updated", &[t]);
    }

    pub fn emit_file_received(&self, path: &str) {
        self.emit_by_name::<()>("file-received", &[&path]);
    }

    pub fn emit_media_items_changed(&self) {
        self.emit_by_name::<()>("media-items-changed", &[]);
    }

    pub fn emit_thumbnail_ready(&self, id: &str, path: &str) {
        self.emit_by_name::<()>("thumbnail-ready", &[&id, &path]);
    }

    pub fn emit_media_fetched(&self, request_id: &str, id: &str, path: &str) {
        self.emit_by_name::<()>("media-fetched", &[&request_id, &id, &path]);
    }

    pub fn emit_media_fetch_failed(&self, id: &str, error: &str) {
        self.emit_by_name::<()>("media-fetch-failed", &[&id, &error]);
    }

    pub fn emit_save_media_progress(&self, progress: crate::backend::SaveMediaProgress) {
        self.emit_by_name::<()>(
            "save-media-progress",
            &[&glib::BoxedAnyObject::new(progress)],
        );
    }

    pub fn emit_save_media_finished(&self, result: crate::backend::SaveMediaResult) {
        self.emit_by_name::<()>("save-media-finished", &[&glib::BoxedAnyObject::new(result)]);
    }

    pub fn emit_media_deleted(
        &self,
        request_id: &str,
        deleted: &[String],
        failed: &[String],
        needs_confirmation: bool,
    ) {
        let deleted = glib::StrV::from(deleted.to_vec());
        let failed = glib::StrV::from(failed.to_vec());
        self.emit_by_name::<()>(
            "media-deleted",
            &[&request_id, &deleted, &failed, &needs_confirmation],
        );
    }

    pub fn emit_open_thread(&self, thread_id: &str) {
        self.emit_by_name::<()>("open-thread", &[&thread_id]);
    }

    pub fn emit_call_log_changed(&self) {
        self.emit_by_name::<()>("call-log-changed", &[]);
    }

    pub fn emit_bluetooth_pairing(&self, stage: &str, detail: &str) {
        self.emit_by_name::<()>("bluetooth-pairing", &[&stage, &detail]);
    }

    pub fn emit_call_command_failed(&self, request_id: &str, error: &str) {
        self.emit_by_name::<()>("call-command-failed", &[&request_id, &error]);
    }

    // ---------------------------------------------------------------------
    // Typed connect helpers
    // ---------------------------------------------------------------------

    pub fn connect_conversations_changed<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "conversations-changed",
            false,
            glib::closure_local!(move |obj: Self| f(&obj)),
        )
    }

    pub fn connect_message_added<F: Fn(&Self, &Message) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "message-added",
            false,
            glib::closure_local!(move |obj: Self, m: BoxedMessage| f(&obj, &m.0)),
        )
    }

    pub fn connect_message_removed<F: Fn(&Self, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "message-removed",
            false,
            glib::closure_local!(move |obj: Self, id: String| f(&obj, &id)),
        )
    }

    pub fn connect_send_result<F: Fn(&Self, &str, bool, &str, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "send-result",
            false,
            glib::closure_local!(move |obj: Self,
                                       request_id: String,
                                       ok: bool,
                                       error: String,
                                       message_id: String| {
                f(&obj, &request_id, ok, &error, &message_id)
            }),
        )
    }

    pub fn connect_attachment_ready<F: Fn(&Self, &str, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "attachment-ready",
            false,
            glib::closure_local!(move |obj: Self, part_id: String, path: String| f(
                &obj, &part_id, &path
            )),
        )
    }

    pub fn connect_contacts_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "contacts-changed",
            false,
            glib::closure_local!(move |obj: Self| f(&obj)),
        )
    }

    pub fn connect_media_sessions_changed<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "media-sessions-changed",
            false,
            glib::closure_local!(move |obj: Self| f(&obj)),
        )
    }

    pub fn connect_volumes_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "volumes-changed",
            false,
            glib::closure_local!(move |obj: Self| f(&obj)),
        )
    }

    pub fn connect_transfer_updated<F: Fn(&Self, &TransferObject) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "transfer-updated",
            false,
            glib::closure_local!(move |obj: Self, t: TransferObject| f(&obj, &t)),
        )
    }

    pub fn connect_media_items_changed<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "media-items-changed",
            false,
            glib::closure_local!(move |obj: Self| f(&obj)),
        )
    }

    pub fn connect_thumbnail_ready<F: Fn(&Self, &str, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "thumbnail-ready",
            false,
            glib::closure_local!(move |obj: Self, id: String, path: String| f(&obj, &id, &path)),
        )
    }

    pub fn connect_media_fetched<F: Fn(&Self, &str, &str, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "media-fetched",
            false,
            glib::closure_local!(
                move |obj: Self, request_id: String, id: String, path: String| {
                    f(&obj, &request_id, &id, &path)
                }
            ),
        )
    }

    pub fn connect_media_fetch_failed<F: Fn(&Self, &str, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "media-fetch-failed",
            false,
            glib::closure_local!(move |obj: Self, id: String, error: String| {
                f(&obj, &id, &error)
            }),
        )
    }

    pub fn connect_save_media_progress<
        F: Fn(&Self, &crate::backend::SaveMediaProgress) + 'static,
    >(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "save-media-progress",
            false,
            glib::closure_local!(move |obj: Self, boxed: glib::BoxedAnyObject| {
                f(&obj, &boxed.borrow::<crate::backend::SaveMediaProgress>())
            }),
        )
    }

    pub fn connect_save_media_finished<F: Fn(&Self, &crate::backend::SaveMediaResult) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "save-media-finished",
            false,
            glib::closure_local!(move |obj: Self, boxed: glib::BoxedAnyObject| {
                f(&obj, &boxed.borrow::<crate::backend::SaveMediaResult>())
            }),
        )
    }

    pub fn connect_media_deleted<F: Fn(&Self, &str, &[String], &[String], bool) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "media-deleted",
            false,
            glib::closure_local!(move |obj: Self,
                                       request_id: String,
                                       deleted: glib::StrV,
                                       failed: glib::StrV,
                                       needs: bool| {
                let deleted: Vec<String> = deleted.iter().map(|s| s.to_string()).collect();
                let failed: Vec<String> = failed.iter().map(|s| s.to_string()).collect();
                f(&obj, &request_id, &deleted, &failed, needs)
            }),
        )
    }

    pub fn connect_calls_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "calls-changed",
            false,
            glib::closure_local!(move |obj: Self| f(&obj)),
        )
    }

    pub fn connect_call_log_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "call-log-changed",
            false,
            glib::closure_local!(move |obj: Self| f(&obj)),
        )
    }

    pub fn connect_bluetooth_pairing<F: Fn(&Self, &str, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "bluetooth-pairing",
            false,
            glib::closure_local!(move |obj: Self, stage: String, detail: String| f(
                &obj, &stage, &detail
            )),
        )
    }

    pub fn emit_apps_changed(&self) {
        self.emit_by_name::<()>("apps-changed", &[]);
    }

    pub fn connect_apps_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "apps-changed",
            false,
            glib::closure_local!(move |obj: Self| f(&obj)),
        )
    }

    /// Also emitted by the application when the daemon's `Webcam*`
    /// properties change.
    pub fn emit_webcam_changed(&self) {
        self.emit_by_name::<()>("webcam-changed", &[]);
    }

    /// A webcam property of this device or the machine's virtual camera
    /// state changed.
    pub fn connect_webcam_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "webcam-changed",
            false,
            glib::closure_local!(move |obj: Self| f(&obj)),
        )
    }

    /// Any enhanced-tier property changed.
    pub fn connect_enhanced_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "enhanced-changed",
            false,
            glib::closure_local!(move |obj: Self| f(&obj)),
        )
    }

    pub fn connect_call_command_failed<F: Fn(&Self, &str, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_closure(
            "call-command-failed",
            false,
            glib::closure_local!(move |obj: Self, request_id: String, error: String| f(
                &obj,
                &request_id,
                &error
            )),
        )
    }

    pub fn connect_open_thread<F: Fn(&Self, &str) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_closure(
            "open-thread",
            false,
            glib::closure_local!(move |obj: Self, thread_id: String| f(&obj, &thread_id)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(id: &str, date: u64, unread: u32) -> Conversation {
        Conversation {
            thread_id: id.into(),
            addresses: vec![format!("+45 {id}")],
            date_ms: date,
            unread_count: unread,
            ..Default::default()
        }
    }

    #[test]
    fn conversations_keep_objects_and_order() {
        let dev = DeviceObject::new(DeviceSnapshot::default());
        dev.set_conversations(vec![conv("a", 30, 1), conv("b", 20, 0), conv("c", 10, 2)]);
        assert_eq!(dev.conversations().n_items(), 3);
        assert_eq!(dev.unread_messages(), 3);
        let b = dev.find_conversation("b").unwrap();
        // b gets a new message and moves to the top; the object is reused.
        let m = Message {
            id: "m".into(),
            thread_id: "b".into(),
            body: "hi".into(),
            date_ms: 40,
            kind: MessageType::Inbox,
            ..Default::default()
        };
        assert!(dev.apply_message(&m, false));
        let first = dev
            .conversations()
            .item(0)
            .and_downcast::<ConversationObject>()
            .unwrap();
        assert_eq!(first, b);
        assert_eq!(first.unread_count(), 1);
        assert_eq!(first.snippet(), "hi");
        assert_eq!(dev.unread_messages(), 4);
        dev.mark_thread_read_local("b");
        assert_eq!(dev.unread_messages(), 3);
        // Unknown thread → false.
        let other = Message {
            thread_id: "zzz".into(),
            ..m
        };
        assert!(!dev.apply_message(&other, false));
        // Re-set with one thread removed keeps the rest.
        dev.set_conversations(vec![conv("b", 40, 0), conv("a", 30, 0)]);
        assert_eq!(dev.conversations().n_items(), 2);
        assert_eq!(
            dev.conversations()
                .item(0)
                .and_downcast::<ConversationObject>()
                .unwrap(),
            b
        );
    }

    #[test]
    fn finds_conversation_by_addresses() {
        let dev = DeviceObject::new(DeviceSnapshot::default());
        dev.set_conversations(vec![conv("a", 1, 0)]);
        assert!(dev
            .find_conversation_by_addresses(&["+45 99 88".to_owned()])
            .is_none());
        assert!(dev
            .find_conversation_by_addresses(&["45a".to_owned()])
            .is_some());
        let mut group = conv("g", 2, 0);
        group.addresses = vec!["+45 11 22".into(), "+45 33 44".into()];
        dev.set_conversations(vec![group]);
        assert!(dev
            .find_conversation_by_addresses(&["45 33 44".to_owned(), "+451122".to_owned()])
            .is_some());
    }
}
