// SPDX-License-Identifier: GPL-3.0-or-later
//! In-process fake daemon (`tether --mock`, cargo feature `mock`).
//!
//! Implements [`Backend`] with two fake devices, a live battery simulation,
//! periodic sample notifications and scripted pairing flows so the UI can be
//! exercised without `tetherd`.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use tokio::sync::Mutex;
use tracing::info;

use super::{
    Backend, BackendError, BackendEvent, DaemonInfo, DeviceKind, DeviceSnapshot, EventSender,
    Notification, NotificationAction, NotificationMessage, PairState, Result,
};

const PHONE_ID: &str = "5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915";
const TABLET_ID: &str = "ad75ecdda3a53bf1323b6f6ab6c3ba3c74acf0effb7fc6402e521ab36868a837";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Default)]
struct State {
    info: DaemonInfo,
    devices: Vec<DeviceSnapshot>,
    notifications: HashMap<String, Vec<Notification>>,
    app_settings: HashMap<String, BTreeMap<String, bool>>,
    next_key: u64,
    qr_active: bool,
}

impl State {
    fn device_mut(&mut self, id: &str) -> Result<&mut DeviceSnapshot> {
        self.devices
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or(BackendError::UnknownDevice)
    }
}

/// Fake backend. Cheap to clone (shared state).
#[derive(Clone)]
pub struct MockBackend {
    state: Arc<Mutex<State>>,
    tx: EventSender,
}

impl std::fmt::Debug for MockBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockBackend").finish_non_exhaustive()
    }
}

fn sample_notifications(next_key: &mut u64) -> Vec<Notification> {
    let mut mk = |package: &str,
                  app: &str,
                  title: &str,
                  text: &str,
                  age_s: u64,
                  reply: bool,
                  conversation: bool| {
        *next_key += 1;
        let mut actions = Vec::new();
        if reply {
            actions.push(NotificationAction {
                index: 0,
                title: "Reply".into(),
                remote_input: true,
                placeholder: "Message".into(),
            });
            actions.push(NotificationAction {
                index: 1,
                title: "Mark as read".into(),
                remote_input: false,
                placeholder: String::new(),
            });
        }
        let when_ms = now_ms().saturating_sub(age_s * 1000);
        let messages = if conversation {
            vec![
                NotificationMessage {
                    sender: title.to_owned(),
                    text: "Hey, are you around?".into(),
                    ts_ms: when_ms.saturating_sub(60_000),
                    from_self: false,
                },
                NotificationMessage {
                    sender: "You".into(),
                    text: "Give me a minute".into(),
                    ts_ms: when_ms.saturating_sub(30_000),
                    from_self: true,
                },
                NotificationMessage {
                    sender: title.to_owned(),
                    text: text.to_owned(),
                    ts_ms: when_ms,
                    from_self: false,
                },
            ]
        } else {
            Vec::new()
        };
        Notification {
            key: format!("0|{package}|{}|null|10234", *next_key),
            package: package.into(),
            app_name: app.into(),
            title: title.into(),
            text: text.into(),
            big_text: String::new(),
            sub_text: String::new(),
            when_ms,
            category: if conversation {
                "msg".into()
            } else {
                String::new()
            },
            ongoing: false,
            clearable: true,
            silent: false,
            conversation,
            conversation_title: if conversation {
                title.into()
            } else {
                String::new()
            },
            icon_path: String::new(),
            app_icon_path: String::new(),
            has_content_intent: true,
            actions,
            messages,
        }
    };
    vec![
        mk(
            "org.telegram.messenger",
            "Telegram",
            "Ada Lovelace",
            "Did you see the pairing code? Mine says 754516.",
            90,
            true,
            true,
        ),
        mk(
            "com.google.android.apps.messaging",
            "Messages",
            "+45 12 34 56 78",
            "Your parcel is out for delivery today between 14:00 and 16:00.",
            60 * 25,
            true,
            false,
        ),
        mk(
            "com.android.vending",
            "Play Store",
            "3 updates available",
            "Tether, Signal and Firefox were updated.",
            60 * 60 * 3,
            false,
            false,
        ),
    ]
}

impl MockBackend {
    /// Create the fake daemon and start its background simulation.
    pub fn new(tx: EventSender) -> Arc<Self> {
        let mut state = State {
            info: DaemonInfo {
                self_id: "0".repeat(64),
                self_name: "mint-desktop".into(),
                version: "0.1.0-mock".into(),
                discoverable: true,
                show_desktop_notifications: true,
            },
            ..Default::default()
        };
        state.devices.push(DeviceSnapshot {
            id: PHONE_ID.into(),
            name: "Galaxy S24".into(),
            kind: DeviceKind::Phone,
            paired: true,
            connected: true,
            reachable: true,
            addresses: vec!["192.168.1.42:7360".into()],
            pair_state: PairState::Paired,
            pairing_sas: String::new(),
            battery_level: 87,
            battery_charging: false,
            model: "SM-S921B".into(),
            manufacturer: "Samsung".into(),
            os_version: "Android 15 (One UI 7)".into(),
            capabilities: vec![
                "battery".into(),
                "deviceinfo".into(),
                "notifications".into(),
                "notifications.reply".into(),
                "blobs".into(),
            ],
            last_seen: now_ms(),
        });
        state.devices.push(DeviceSnapshot {
            id: TABLET_ID.into(),
            name: "Pixel Tablet".into(),
            kind: DeviceKind::Tablet,
            paired: false,
            connected: false,
            reachable: true,
            addresses: vec!["192.168.1.77:7360".into()],
            pair_state: PairState::None,
            pairing_sas: String::new(),
            battery_level: -1,
            battery_charging: false,
            model: String::new(),
            manufacturer: String::new(),
            os_version: String::new(),
            capabilities: Vec::new(),
            last_seen: now_ms(),
        });
        let mut next_key = 0;
        state
            .notifications
            .insert(PHONE_ID.into(), sample_notifications(&mut next_key));
        state.next_key = next_key;
        state.app_settings.insert(
            PHONE_ID.into(),
            [
                ("org.telegram.messenger", true),
                ("com.google.android.apps.messaging", true),
                ("com.android.vending", false),
                ("com.whatsapp", true),
                ("com.spotify.music", false),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
        );

        let backend = Arc::new(Self {
            state: Arc::new(Mutex::new(state)),
            tx,
        });
        let sim = backend.clone();
        tokio::spawn(async move { sim.simulate().await });
        backend
    }

    async fn emit(&self, ev: BackendEvent) {
        let _ = self.tx.send(ev).await;
    }

    async fn emit_device(&self, id: &str) {
        let snap = {
            let st = self.state.lock().await;
            st.devices.iter().find(|d| d.id == id).cloned()
        };
        if let Some(snap) = snap {
            self.emit(BackendEvent::DeviceChanged(snap)).await;
        }
    }

    /// Background script: initial availability, battery drain, new
    /// notifications, an incoming pair request from the tablet, a reply request.
    async fn simulate(self: Arc<Self>) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        {
            let st = self.state.lock().await;
            self.emit(BackendEvent::DaemonAvailable {
                info: st.info.clone(),
                devices: st.devices.clone(),
            })
            .await;
        }
        let mut tick: u64 = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            tick += 1;

            if tick % 6 == 0 {
                let mut st = self.state.lock().await;
                if let Ok(d) = st.device_mut(PHONE_ID) {
                    if d.connected && d.battery_level >= 0 {
                        if d.battery_charging {
                            d.battery_level = (d.battery_level + 3).min(100);
                            if d.battery_level == 100 {
                                d.battery_charging = false;
                            }
                        } else {
                            d.battery_level -= 1;
                            if d.battery_level <= 12 {
                                d.battery_charging = true;
                            }
                        }
                        d.last_seen = now_ms();
                    }
                }
                drop(st);
                self.emit_device(PHONE_ID).await;
            }

            if tick == 8 {
                // The tablet asks to pair with us.
                let mut st = self.state.lock().await;
                if let Ok(d) = st.device_mut(TABLET_ID) {
                    if d.pair_state == PairState::None && !d.paired {
                        d.pair_state = PairState::RequestedByPeer;
                        d.pairing_sas = "754516".into();
                    }
                }
                drop(st);
                self.emit_device(TABLET_ID).await;
            }

            if tick % 20 == 0 {
                let n = {
                    let mut st = self.state.lock().await;
                    st.next_key += 1;
                    let key = format!("0|com.whatsapp|{}|null|10123", st.next_key);
                    let n = Notification {
                        key,
                        package: "com.whatsapp".into(),
                        app_name: "WhatsApp".into(),
                        title: "Grace Hopper".into(),
                        text: format!("Ping #{} from the mock daemon", tick / 20),
                        when_ms: now_ms(),
                        conversation: true,
                        conversation_title: "Grace Hopper".into(),
                        clearable: true,
                        has_content_intent: true,
                        actions: vec![NotificationAction {
                            index: 0,
                            title: "Reply".into(),
                            remote_input: true,
                            placeholder: "Type a message".into(),
                        }],
                        ..Default::default()
                    };
                    st.notifications
                        .entry(PHONE_ID.into())
                        .or_default()
                        .insert(0, n.clone());
                    n
                };
                self.emit(BackendEvent::NotificationPosted {
                    device_id: PHONE_ID.into(),
                    notification: n,
                })
                .await;
            }

            if tick == 30 {
                // Simulate the user clicking "Reply" on a desktop notification.
                let key = {
                    let st = self.state.lock().await;
                    st.notifications
                        .get(PHONE_ID)
                        .and_then(|v| v.iter().find(|n| n.reply_action().is_some()))
                        .map(|n| n.key.clone())
                };
                if let Some(key) = key {
                    self.emit(BackendEvent::ReplyRequested {
                        device_id: PHONE_ID.into(),
                        key,
                    })
                    .await;
                }
            }
        }
    }
}

#[async_trait]
impl Backend for MockBackend {
    fn name(&self) -> &'static str {
        "mock"
    }

    async fn daemon_info(&self) -> Result<DaemonInfo> {
        Ok(self.state.lock().await.info.clone())
    }

    async fn set_self_name(&self, name: &str) -> Result<()> {
        let info = {
            let mut st = self.state.lock().await;
            st.info.self_name = name.to_owned();
            st.info.clone()
        };
        self.emit(BackendEvent::DaemonChanged(info)).await;
        Ok(())
    }

    async fn set_discoverable(&self, discoverable: bool) -> Result<()> {
        let info = {
            let mut st = self.state.lock().await;
            st.info.discoverable = discoverable;
            st.info.clone()
        };
        self.emit(BackendEvent::DaemonChanged(info)).await;
        Ok(())
    }

    async fn set_show_desktop_notifications(&self, show: bool) -> Result<()> {
        let info = {
            let mut st = self.state.lock().await;
            st.info.show_desktop_notifications = show;
            st.info.clone()
        };
        self.emit(BackendEvent::DaemonChanged(info)).await;
        Ok(())
    }

    async fn list_devices(&self) -> Result<Vec<DeviceSnapshot>> {
        Ok(self.state.lock().await.devices.clone())
    }

    async fn start_discovery(&self) -> Result<()> {
        Ok(())
    }

    async fn add_manual_address(&self, address: &str) -> Result<()> {
        info!(address, "mock: AddManualAddress");
        if address.trim().is_empty() {
            return Err(BackendError::Daemon("address must not be empty".into()));
        }
        // Pretend a new, unpaired phone answered at that address.
        let snap = DeviceSnapshot {
            id: format!("{:0>64x}", address.bytes().map(u64::from).sum::<u64>()),
            name: format!("Phone at {address}"),
            kind: DeviceKind::Phone,
            paired: false,
            connected: false,
            reachable: true,
            addresses: vec![address.to_owned()],
            pair_state: PairState::None,
            battery_level: -1,
            last_seen: now_ms(),
            ..Default::default()
        };
        self.state.lock().await.devices.push(snap.clone());
        self.emit(BackendEvent::DeviceAdded(snap)).await;
        Ok(())
    }

    async fn generate_pairing_qr(&self) -> Result<String> {
        let (id, name) = {
            let mut st = self.state.lock().await;
            st.qr_active = true;
            (st.info.self_id.clone(), st.info.self_name.clone())
        };
        Ok(format!(
            "tether://pair?v=1&id={id}&n={name}&a=192.168.1.10:7360&a=10.0.0.5:7360&s=AAECAwQFBgcICQoLDA0ODw"
        ))
    }

    async fn cancel_pairing_qr(&self) -> Result<()> {
        self.state.lock().await.qr_active = false;
        Ok(())
    }

    async fn request_pair(&self, device_id: &str) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            let d = st.device_mut(device_id)?;
            d.pair_state = PairState::RequestedByUs;
            d.pairing_sas.clear();
        }
        self.emit_device(device_id).await;
        // Peer answers after a moment with its nonce → SAS known.
        let me = self.clone();
        let id = device_id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            {
                let mut st = me.state.lock().await;
                if let Ok(d) = st.device_mut(&id) {
                    if d.pair_state == PairState::RequestedByUs {
                        d.pair_state = PairState::Confirming;
                        d.pairing_sas = "246492".into();
                    }
                }
            }
            me.emit_device(&id).await;
        });
        Ok(())
    }

    async fn confirm_pair(&self, device_id: &str) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            let d = st.device_mut(device_id)?;
            if !d.pair_state.in_progress() {
                return Err(BackendError::Daemon("no pairing in progress".into()));
            }
            d.pair_state = PairState::Paired;
            d.pairing_sas.clear();
            d.paired = true;
            d.connected = true;
            d.battery_level = 64;
            d.model = "Pixel Tablet".into();
            d.manufacturer = "Google".into();
            d.os_version = "Android 15".into();
            d.capabilities = vec![
                "battery".into(),
                "deviceinfo".into(),
                "notifications".into(),
            ];
        }
        self.emit_device(device_id).await;
        self.emit(BackendEvent::PairingFinished {
            device_id: device_id.to_owned(),
            success: true,
            reason: String::new(),
        })
        .await;
        Ok(())
    }

    async fn reject_pair(&self, device_id: &str) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            let d = st.device_mut(device_id)?;
            d.pair_state = PairState::None;
            d.pairing_sas.clear();
        }
        self.emit_device(device_id).await;
        self.emit(BackendEvent::PairingFinished {
            device_id: device_id.to_owned(),
            success: false,
            reason: "rejected".into(),
        })
        .await;
        Ok(())
    }

    async fn unpair(&self, device_id: &str) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            let d = st.device_mut(device_id)?;
            d.paired = false;
            d.connected = false;
            d.pair_state = PairState::None;
            d.pairing_sas.clear();
            d.battery_level = -1;
            st.notifications.remove(device_id);
        }
        self.emit_device(device_id).await;
        Ok(())
    }

    async fn connect_device(&self, device_id: &str) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            let d = st.device_mut(device_id)?;
            if !d.paired {
                return Err(BackendError::Daemon("device is not paired".into()));
            }
            d.connected = true;
            d.last_seen = now_ms();
        }
        self.emit_device(device_id).await;
        Ok(())
    }

    async fn disconnect_device(&self, device_id: &str) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            let d = st.device_mut(device_id)?;
            d.connected = false;
        }
        self.emit_device(device_id).await;
        Ok(())
    }

    async fn get_notifications(&self, device_id: &str) -> Result<Vec<Notification>> {
        let st = self.state.lock().await;
        st.devices
            .iter()
            .find(|d| d.id == device_id)
            .ok_or(BackendError::UnknownDevice)?;
        Ok(st.notifications.get(device_id).cloned().unwrap_or_default())
    }

    async fn activate_notification(
        &self,
        device_id: &str,
        key: &str,
        index: i32,
        reply_text: &str,
    ) -> Result<()> {
        info!(
            device_id,
            key, index, reply_text, "mock: ActivateNotification"
        );
        let removed = {
            let mut st = self.state.lock().await;
            let list = st.notifications.entry(device_id.to_owned()).or_default();
            let Some(pos) = list.iter().position(|n| n.key == key) else {
                return Err(BackendError::Daemon("unknown notification key".into()));
            };
            let is_reply = list[pos]
                .actions
                .iter()
                .any(|a| a.remote_input && i32::try_from(a.index) == Ok(index));
            if is_reply {
                // Append our reply to the conversation and keep the notification.
                let n = &mut list[pos];
                n.messages.push(NotificationMessage {
                    sender: "You".into(),
                    text: reply_text.to_owned(),
                    ts_ms: now_ms(),
                    from_self: true,
                });
                n.text = reply_text.to_owned();
                n.when_ms = now_ms();
                Some(n.clone())
            } else {
                // Opening / other actions dismiss the notification on the phone.
                list.remove(pos);
                None
            }
        };
        match removed {
            Some(updated) => {
                self.emit(BackendEvent::NotificationPosted {
                    device_id: device_id.to_owned(),
                    notification: updated,
                })
                .await
            }
            None => {
                self.emit(BackendEvent::NotificationRemoved {
                    device_id: device_id.to_owned(),
                    key: key.to_owned(),
                })
                .await
            }
        }
        Ok(())
    }

    async fn dismiss_notification(&self, device_id: &str, key: &str) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            if let Some(list) = st.notifications.get_mut(device_id) {
                list.retain(|n| n.key != key);
            }
        }
        self.emit(BackendEvent::NotificationRemoved {
            device_id: device_id.to_owned(),
            key: key.to_owned(),
        })
        .await;
        Ok(())
    }

    async fn get_app_notification_settings(
        &self,
        device_id: &str,
    ) -> Result<BTreeMap<String, bool>> {
        Ok(self
            .state
            .lock()
            .await
            .app_settings
            .get(device_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn set_app_notifications_enabled(
        &self,
        device_id: &str,
        package: &str,
        enabled: bool,
    ) -> Result<()> {
        self.state
            .lock()
            .await
            .app_settings
            .entry(device_id.to_owned())
            .or_default()
            .insert(package.to_owned(), enabled);
        Ok(())
    }

    async fn start_service(&self) -> Result<DaemonInfo> {
        self.daemon_info().await
    }
}
