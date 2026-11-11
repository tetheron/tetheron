// SPDX-License-Identifier: GPL-3.0-or-later
//! In-process fake daemon (`tether --mock`, cargo feature `mock`).
//!
//! Implements [`Backend`] with two fake devices, a live battery simulation,
//! periodic sample notifications, scripted pairing flows and — for Milestone 2 —
//! 20 SMS/MMS threads (~200 messages, a few image attachments), 40 contacts, a
//! playing media session, volumes, connectivity/DND/ring state, a 300-item
//! photo index with lazily rendered thumbnails, progressing file transfers,
//! clipboard pushes and a periodic incoming message so every live UI path is
//! exercised without `tetherd`.
//!
//! Generated PNGs live under `$TMPDIR/tether-mock-<pid>/`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use tokio::sync::Mutex;
use tracing::info;

use super::mock_data::{self as data, Rng};
use super::{
    Backend, BackendError, BackendEvent, ClipboardSyncMode, Contact, Conversation, DaemonInfo,
    DeviceKind, DeviceSnapshot, DndFilter, EventSender, MediaAction, MediaItem, MediaKind,
    MediaPage, MediaSession, Message, MessageType, Notification, NotificationAction,
    NotificationMessage, OfferedFile, PairState, Result, SimInfo, Transfer, TransferDirection,
    TransferFile, TransferState, Volume,
};

const PHONE_ID: &str = "5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915";
const TABLET_ID: &str = "ad75ecdda3a53bf1323b6f6ab6c3ba3c74acf0effb7fc6402e521ab36868a837";

/// Everything the phone advertises in the mock.
const PHONE_CAPABILITIES: &[&str] = &[
    "battery",
    "deviceinfo",
    "notifications",
    "notifications.reply",
    "blobs",
    "disconnect",
    "messages",
    "messages.mms",
    "contacts",
    "media",
    "volume",
    "dnd",
    "ring",
    "connectivity",
    "clipboard",
    "files",
    "photos",
];

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

struct Track {
    title: &'static str,
    artist: &'static str,
    album: &'static str,
    duration_ms: u64,
}

const TRACKS: &[Track] = &[
    Track {
        title: "Blue Monday",
        artist: "New Order",
        album: "Power, Corruption & Lies",
        duration_ms: 447_000,
    },
    Track {
        title: "Teardrop",
        artist: "Massive Attack",
        album: "Mezzanine",
        duration_ms: 331_000,
    },
    Track {
        title: "Midnight City",
        artist: "M83",
        album: "Hurry Up, We're Dreaming",
        duration_ms: 243_000,
    },
    Track {
        title: "Strobe",
        artist: "deadmau5",
        album: "For Lack of a Better Name",
        duration_ms: 637_000,
    },
];

#[derive(Default)]
struct State {
    info: DaemonInfo,
    devices: Vec<DeviceSnapshot>,
    notifications: HashMap<String, Vec<Notification>>,
    app_settings: HashMap<String, BTreeMap<String, bool>>,
    next_key: u64,
    qr_active: bool,
    // --- Milestone 2 (all for the phone) ---
    dir: PathBuf,
    conversations: Vec<Conversation>,
    messages: Vec<Message>,
    contacts: Vec<Contact>,
    sessions: Vec<MediaSession>,
    track_index: usize,
    volumes: Vec<Volume>,
    transfers: Vec<Transfer>,
    media: Vec<MediaItem>,
    deleted_media: HashSet<String>,
    fetched: HashMap<String, String>,
    next_id: u64,
    rng: Option<Rng>,
}

impl State {
    fn device_mut(&mut self, id: &str) -> Result<&mut DeviceSnapshot> {
        self.devices
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or(BackendError::UnknownDevice)
    }

    fn require_phone(&self, id: &str) -> Result<()> {
        if id == PHONE_ID {
            Ok(())
        } else if self.devices.iter().any(|d| d.id == id) {
            Err(BackendError::Daemon(
                "this device does not support that feature".into(),
            ))
        } else {
            Err(BackendError::UnknownDevice)
        }
    }

    fn next_id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }

    fn rng(&mut self) -> &mut Rng {
        self.rng.get_or_insert_with(|| Rng::new(0x5eed))
    }

    /// Recompute a conversation's snippet/date/unread from its messages and
    /// move it to the top when it has the newest message.
    fn refresh_conversation(&mut self, thread_id: &str) {
        let (snippet, date, unread, count) = {
            let mut msgs: Vec<&Message> = self
                .messages
                .iter()
                .filter(|m| m.thread_id == thread_id)
                .collect();
            msgs.sort_by(|a, b| b.date_ms.cmp(&a.date_ms));
            let Some(newest) = msgs.first() else { return };
            (
                data::snippet_for(newest),
                newest.date_ms,
                msgs.iter()
                    .filter(|m| !m.read && m.kind == MessageType::Inbox)
                    .count() as u32,
                msgs.len() as u32,
            )
        };
        if let Some(c) = self
            .conversations
            .iter_mut()
            .find(|c| c.thread_id == thread_id)
        {
            c.snippet = snippet;
            c.date_ms = date;
            c.unread_count = unread;
            c.message_count = count;
        }
        self.conversations.sort_by(|a, b| b.date_ms.cmp(&a.date_ms));
    }

    fn contact_for(&self, address: &str) -> Option<&Contact> {
        let norm = data::normalize_address(address);
        if norm.is_empty() {
            return None;
        }
        self.contacts.iter().find(|c| {
            c.phones
                .iter()
                .any(|(_, n)| data::normalize_address(n) == norm)
        })
    }

    fn display_name_for(&self, addresses: &[String]) -> String {
        let names: Vec<String> = addresses
            .iter()
            .filter_map(|a| self.contact_for(a).map(|c| c.display_name.clone()))
            .collect();
        if names.len() == addresses.len() {
            names.join(", ")
        } else if names.is_empty() {
            String::new()
        } else {
            addresses
                .iter()
                .map(|a| {
                    self.contact_for(a)
                        .map(|c| c.display_name.clone())
                        .unwrap_or_else(|| a.clone())
                })
                .collect::<Vec<_>>()
                .join(", ")
        }
    }

    fn make_session(&mut self, playing: bool, position_ms: u64) -> MediaSession {
        let t = &TRACKS[self.track_index % TRACKS.len()];
        let art = self
            .dir
            .join(format!("art-{}.png", self.track_index % TRACKS.len()));
        if !art.exists() {
            data::render_album_art(&art, 11 + self.track_index as u64);
        }
        MediaSession {
            id: "session-spotify".into(),
            package: "com.spotify.music".into(),
            app_name: "Spotify".into(),
            title: t.title.into(),
            artist: t.artist.into(),
            album: t.album.into(),
            art_path: art.to_string_lossy().into_owned(),
            playing,
            position_ms,
            position_ts_ms: now_ms(),
            duration_ms: t.duration_ms,
            can_seek: true,
            can_next: true,
            can_prev: true,
            can_pause: true,
            can_play: true,
            playback_speed: 1.0,
        }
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
        let dir = data::scratch_dir();
        let mut rng = Rng::new(0x7e7e_2026);
        let now = now_ms();
        let contacts = data::contacts(40, &dir, &mut rng);
        let (conversations, messages) = data::threads(&contacts, &dir, now, &mut rng);
        let media = data::media_items(300, now, &mut rng);

        let mut state = State {
            info: DaemonInfo {
                self_id: "0".repeat(64),
                self_name: "mint-desktop".into(),
                version: "0.1.0-mock".into(),
                discoverable: true,
                show_desktop_notifications: true,
                download_dir: dir.join("Downloads").to_string_lossy().into_owned(),
                auto_accept_files: true,
                clipboard_sync: ClipboardSyncMode::Both,
                message_notifications: true,
            },
            dir: dir.clone(),
            conversations,
            messages,
            contacts,
            media,
            rng: Some(rng),
            ..Default::default()
        };
        let _ = std::fs::create_dir_all(dir.join("Downloads"));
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
            capabilities: PHONE_CAPABILITIES.iter().map(|s| (*s).to_owned()).collect(),
            last_seen: now,
            held: false,
            dnd_filter: DndFilter::All,
            dnd_can_change: true,
            sims: vec![
                SimInfo {
                    sub_id: 1,
                    carrier: "Telia".into(),
                    network_type: "5G".into(),
                    level: 3,
                    data_active: true,
                },
                SimInfo {
                    sub_id: 2,
                    carrier: "Lebara".into(),
                    network_type: "LTE".into(),
                    level: 2,
                    data_active: false,
                },
            ],
            wifi_ssid: "Hopper-5G".into(),
            wifi_level: 4,
            airplane_mode: false,
            ringing: false,
            last_clipboard: String::new(),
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
            last_seen: now,
            wifi_level: -1,
            ..Default::default()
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
        let session = state.make_session(true, 61_000);
        state.sessions.push(session);
        state.volumes = vec![
            Volume {
                stream: "music".into(),
                level: 9,
                max: 15,
                muted: false,
            },
            Volume {
                stream: "ring".into(),
                level: 5,
                max: 7,
                muted: false,
            },
            Volume {
                stream: "notification".into(),
                level: 4,
                max: 7,
                muted: false,
            },
            Volume {
                stream: "alarm".into(),
                level: 6,
                max: 7,
                muted: false,
            },
            Volume {
                stream: "call".into(),
                level: 3,
                max: 5,
                muted: false,
            },
        ];
        // One finished incoming transfer and one outgoing that will progress.
        let received = dir.join("Downloads").join("holiday-plan.pdf");
        let _ = std::fs::write(&received, b"%PDF-1.4 mock\n");
        state.transfers.push(Transfer {
            transfer_id: "transfer-1".into(),
            direction: TransferDirection::In,
            files: vec![TransferFile {
                name: "holiday-plan.pdf".into(),
                size: 482_311,
                mime: "application/pdf".into(),
                bytes_done: 482_311,
                path: received.to_string_lossy().into_owned(),
                state: "done".into(),
            }],
            bytes_done: 482_311,
            bytes_total: 482_311,
            state: TransferState::Done,
            error: String::new(),
            started_ms: now - 3_600_000,
        });
        state.transfers.push(Transfer {
            transfer_id: "transfer-2".into(),
            direction: TransferDirection::Out,
            files: vec![
                TransferFile {
                    name: "tether_0.1.0-1_amd64.deb".into(),
                    size: 9_400_000,
                    mime: "application/vnd.debian.binary-package".into(),
                    bytes_done: 0,
                    path: String::new(),
                    state: "running".into(),
                },
                TransferFile {
                    name: "notes.txt".into(),
                    size: 2_048,
                    mime: "text/plain".into(),
                    bytes_done: 0,
                    path: String::new(),
                    state: "offered".into(),
                },
            ],
            bytes_done: 0,
            bytes_total: 9_402_048,
            state: TransferState::Running,
            error: String::new(),
            started_ms: now,
        });
        state.next_id = 10;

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

    async fn emit_daemon(&self) {
        let info = self.state.lock().await.info.clone();
        self.emit(BackendEvent::DaemonChanged(info)).await;
    }

    async fn emit_sessions(&self) {
        let sessions = self.state.lock().await.sessions.clone();
        self.emit(BackendEvent::MediaSessionsChanged {
            device_id: PHONE_ID.into(),
            sessions,
        })
        .await;
    }

    async fn emit_transfer(&self, transfer: Transfer) {
        self.emit(BackendEvent::TransferUpdated {
            device_id: PHONE_ID.into(),
            transfer,
        })
        .await;
    }

    /// Advance every running transfer by a chunk; returns updated transfers
    /// and the paths of files that just completed (incoming only).
    async fn step_transfers(&self) -> (Vec<Transfer>, Vec<String>) {
        let mut st = self.state.lock().await;
        let dir = st.dir.clone();
        let mut updated = Vec::new();
        let mut received = Vec::new();
        for t in st.transfers.iter_mut() {
            if !matches!(t.state, TransferState::Running | TransferState::Accepted) {
                continue;
            }
            t.state = TransferState::Running;
            let step = (t.bytes_total / 12).max(1);
            t.bytes_done = (t.bytes_done + step).min(t.bytes_total);
            let mut remaining = t.bytes_done;
            let incoming = t.direction == TransferDirection::In;
            for f in t.files.iter_mut() {
                let done = remaining.min(f.size);
                remaining -= done;
                let was_done = f.bytes_done >= f.size;
                f.bytes_done = done;
                f.state = if done >= f.size {
                    "done".into()
                } else if done > 0 {
                    "running".into()
                } else {
                    "offered".into()
                };
                if incoming && done >= f.size && !was_done {
                    let path = dir.join("Downloads").join(&f.name);
                    let _ = std::fs::write(&path, format!("mock file {}\n", f.name));
                    f.path = path.to_string_lossy().into_owned();
                    received.push(f.path.clone());
                }
            }
            if t.bytes_done >= t.bytes_total {
                t.state = TransferState::Done;
            }
            updated.push(t.clone());
        }
        (updated, received)
    }

    /// Background script: initial availability, battery drain, new
    /// notifications, an incoming pair request from the tablet, a reply
    /// request, media position, incoming messages, transfers, clipboard.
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

            if tick == 50 {
                // "Reply" on the daemon's message notification for the newest thread.
                let key = {
                    let st = self.state.lock().await;
                    st.conversations
                        .first()
                        .map(|c| format!("thread:{}", c.thread_id))
                };
                if let Some(key) = key {
                    self.emit(BackendEvent::ReplyRequested {
                        device_id: PHONE_ID.into(),
                        key,
                    })
                    .await;
                }
            }

            // --- Media: advance the track, change it when it ends. ----------
            {
                let mut changed = false;
                {
                    let mut st = self.state.lock().await;
                    let connected = st.devices.iter().any(|d| d.id == PHONE_ID && d.connected);
                    if connected {
                        if let Some(s) = st.sessions.first().cloned() {
                            let pos = s.position_at(now_ms());
                            if s.playing && pos >= s.duration_ms {
                                st.track_index += 1;
                                let next = st.make_session(true, 0);
                                st.sessions[0] = next;
                                changed = true;
                            } else if tick % 10 == 0 {
                                // Periodic resync like a real phone would send.
                                st.sessions[0].position_ms = pos;
                                st.sessions[0].position_ts_ms = now_ms();
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    self.emit_sessions().await;
                }
            }

            // --- Transfers progress. -----------------------------------------
            if tick % 2 == 0 {
                let (updated, received) = self.step_transfers().await;
                for t in updated {
                    self.emit_transfer(t).await;
                }
                for path in received {
                    self.emit(BackendEvent::FileReceived {
                        device_id: PHONE_ID.into(),
                        path,
                    })
                    .await;
                }
            }

            // --- An incoming file from the phone (auto-accept on). -----------
            if tick == 14 {
                let (auto, transfer) = {
                    let mut st = self.state.lock().await;
                    let id = st.next_id("transfer");
                    let t = Transfer {
                        transfer_id: id,
                        direction: TransferDirection::In,
                        files: vec![TransferFile {
                            name: "IMG_20261108_1142.jpg".into(),
                            size: 3_100_000,
                            mime: "image/jpeg".into(),
                            bytes_done: 0,
                            path: String::new(),
                            state: "offered".into(),
                        }],
                        bytes_done: 0,
                        bytes_total: 3_100_000,
                        state: if st.info.auto_accept_files {
                            TransferState::Running
                        } else {
                            TransferState::Offered
                        },
                        error: String::new(),
                        started_ms: now_ms(),
                    };
                    st.transfers.insert(0, t.clone());
                    (st.info.auto_accept_files, t)
                };
                if auto {
                    self.emit_transfer(transfer).await;
                } else {
                    self.emit(BackendEvent::FileOffered {
                        device_id: PHONE_ID.into(),
                        transfer_id: transfer.transfer_id.clone(),
                        files: transfer
                            .files
                            .iter()
                            .map(|f| OfferedFile {
                                name: f.name.clone(),
                                size: f.size,
                                mime: f.mime.clone(),
                            })
                            .collect(),
                    })
                    .await;
                    self.emit_transfer(transfer).await;
                }
            }

            // --- Incoming message every 25 s. --------------------------------
            if tick % 25 == 0 {
                let msg = {
                    let mut st = self.state.lock().await;
                    let connected = st.devices.iter().any(|d| d.id == PHONE_ID && d.connected);
                    if connected && !st.conversations.is_empty() {
                        let idx = st.rng().below(6) as usize;
                        let conv = st.conversations[idx].clone();
                        let body = format!(
                            "{} (mock #{})",
                            [
                                "Are you there?",
                                "Look at this!",
                                "Call me back please",
                                "Done ✅"
                            ][(tick / 25 % 4) as usize],
                            tick / 25
                        );
                        let id = st.next_id("live-msg");
                        let sender_name = if conv.is_group() {
                            st.contact_for(&conv.addresses[0])
                                .map(|c| c.display_name.clone())
                                .unwrap_or_default()
                        } else {
                            conv.display_name.clone()
                        };
                        let m = Message {
                            id,
                            thread_id: conv.thread_id.clone(),
                            addresses: conv.addresses.clone(),
                            body,
                            date_ms: now_ms(),
                            kind: MessageType::Inbox,
                            read: false,
                            sub_id: 1,
                            mms: conv.is_group(),
                            subject: String::new(),
                            attachments: Vec::new(),
                            sender_name,
                            pending: false,
                        };
                        st.messages.push(m.clone());
                        st.refresh_conversation(&conv.thread_id);
                        Some(m)
                    } else {
                        None
                    }
                };
                if let Some(m) = msg {
                    self.emit(BackendEvent::MessageAdded {
                        device_id: PHONE_ID.into(),
                        message: m,
                    })
                    .await;
                    self.emit(BackendEvent::ConversationsChanged {
                        device_id: PHONE_ID.into(),
                    })
                    .await;
                }
            }

            // --- Clipboard pushed from the phone. ----------------------------
            if tick == 45 || tick % 120 == 0 {
                let text = format!(
                    "https://example.org/shared-from-phone?t={}",
                    now_ms() / 1000
                );
                {
                    let mut st = self.state.lock().await;
                    if let Ok(d) = st.device_mut(PHONE_ID) {
                        d.last_clipboard = text.clone();
                    }
                }
                self.emit_device(PHONE_ID).await;
                self.emit(BackendEvent::ClipboardReceived {
                    device_id: PHONE_ID.into(),
                    text,
                })
                .await;
            }

            // --- Connectivity wobble. -----------------------------------------
            if tick % 40 == 0 {
                {
                    let mut st = self.state.lock().await;
                    let lvl = (tick / 40 % 4) as u32 + 1;
                    if let Ok(d) = st.device_mut(PHONE_ID) {
                        if let Some(sim) = d.sims.first_mut() {
                            sim.level = lvl;
                        }
                        d.wifi_level = (lvl as i32 + 1).min(4);
                    }
                }
                self.emit_device(PHONE_ID).await;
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
        self.state.lock().await.info.self_name = name.to_owned();
        self.emit_daemon().await;
        Ok(())
    }

    async fn set_discoverable(&self, discoverable: bool) -> Result<()> {
        self.state.lock().await.info.discoverable = discoverable;
        self.emit_daemon().await;
        Ok(())
    }

    async fn set_show_desktop_notifications(&self, show: bool) -> Result<()> {
        self.state.lock().await.info.show_desktop_notifications = show;
        self.emit_daemon().await;
        Ok(())
    }

    async fn set_download_dir(&self, dir: &str) -> Result<()> {
        if dir.trim().is_empty() {
            return Err(BackendError::Daemon(
                "download directory must not be empty".into(),
            ));
        }
        self.state.lock().await.info.download_dir = dir.to_owned();
        self.emit_daemon().await;
        Ok(())
    }

    async fn set_auto_accept_files(&self, auto: bool) -> Result<()> {
        self.state.lock().await.info.auto_accept_files = auto;
        self.emit_daemon().await;
        Ok(())
    }

    async fn set_clipboard_sync(&self, mode: ClipboardSyncMode) -> Result<()> {
        self.state.lock().await.info.clipboard_sync = mode;
        self.emit_daemon().await;
        Ok(())
    }

    async fn set_message_notifications(&self, enabled: bool) -> Result<()> {
        self.state.lock().await.info.message_notifications = enabled;
        self.emit_daemon().await;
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
            wifi_level: -1,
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

    async fn accept_file_offer(
        &self,
        device_id: &str,
        transfer_id: &str,
        accept: bool,
    ) -> Result<()> {
        info!(device_id, transfer_id, accept, "mock: AcceptFileOffer");
        let transfer = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            let Some(t) = st
                .transfers
                .iter_mut()
                .find(|t| t.transfer_id == transfer_id)
            else {
                return Err(BackendError::Daemon("unknown transfer".into()));
            };
            t.state = if accept {
                TransferState::Accepted
            } else {
                TransferState::Rejected
            };
            t.clone()
        };
        self.emit_transfer(transfer).await;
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
            d.held = false;
            d.battery_level = 64;
            d.model = "Pixel Tablet".into();
            d.manufacturer = "Google".into();
            d.os_version = "Android 15".into();
            // A reduced capability set shows the UI hiding features.
            d.capabilities = [
                "battery",
                "deviceinfo",
                "notifications",
                "disconnect",
                "media",
                "volume",
                "clipboard",
            ]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
            d.wifi_ssid = "Hopper-5G".into();
            d.wifi_level = 3;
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
            d.held = false;
            d.pair_state = PairState::None;
            d.pairing_sas.clear();
            d.battery_level = -1;
            d.capabilities.clear();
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
            d.held = false;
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
            // ADR-0012: hold until Connect.
            d.held = true;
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

    // --- messages ------------------------------------------------------------

    async fn get_conversations(
        &self,
        device_id: &str,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Conversation>> {
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        let iter = st.conversations.iter().skip(offset as usize);
        Ok(if limit == 0 {
            iter.cloned().collect()
        } else {
            iter.take(limit as usize).cloned().collect()
        })
    }

    async fn get_messages(
        &self,
        device_id: &str,
        thread_id: &str,
        before_ms: u64,
        limit: u32,
    ) -> Result<Vec<Message>> {
        // A little latency so the loading states are visible.
        tokio::time::sleep(Duration::from_millis(120)).await;
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        let mut msgs: Vec<Message> = st
            .messages
            .iter()
            .filter(|m| m.thread_id == thread_id && (before_ms == 0 || m.date_ms < before_ms))
            .cloned()
            .collect();
        msgs.sort_by(|a, b| b.date_ms.cmp(&a.date_ms));
        if limit > 0 {
            msgs.truncate(limit as usize);
        }
        Ok(msgs)
    }

    async fn get_message(&self, device_id: &str, message_id: &str) -> Result<Message> {
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        st.messages
            .iter()
            .find(|m| m.id == message_id)
            .cloned()
            .ok_or_else(|| BackendError::Daemon("unknown message".into()))
    }

    async fn send_message(
        &self,
        device_id: &str,
        addresses: &[String],
        body: &str,
        sub_id: i32,
        attachment_paths: &[String],
    ) -> Result<String> {
        info!(
            device_id,
            ?addresses,
            sub_id,
            attachments = attachment_paths.len(),
            "mock: SendMessage"
        );
        if addresses.is_empty() {
            return Err(BackendError::Daemon("no recipients".into()));
        }
        let (request_id, message, new_thread) = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            let norm: Vec<String> = addresses
                .iter()
                .map(|a| data::normalize_address(a))
                .collect();
            let existing = st.conversations.iter().find(|c| {
                let mut a: Vec<String> = c
                    .addresses
                    .iter()
                    .map(|x| data::normalize_address(x))
                    .collect();
                let mut b = norm.clone();
                a.sort();
                b.sort();
                a == b
            });
            let (thread_id, new_thread) = match existing {
                Some(c) => (c.thread_id.clone(), false),
                None => (st.next_id("live-thread"), true),
            };
            if new_thread {
                let display_name = st.display_name_for(addresses);
                let photo_path = st
                    .contact_for(&addresses[0])
                    .map(|c| c.photo_path.clone())
                    .unwrap_or_default();
                st.conversations.insert(
                    0,
                    Conversation {
                        thread_id: thread_id.clone(),
                        addresses: addresses.to_vec(),
                        display_name,
                        snippet: String::new(),
                        date_ms: now_ms(),
                        unread_count: 0,
                        message_count: 0,
                        archived: false,
                        photo_path,
                    },
                );
            }
            let attachments = attachment_paths
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let path = PathBuf::from(p);
                    let mime = match path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.to_ascii_lowercase())
                    {
                        Some(e) if ["png"].contains(&e.as_str()) => "image/png",
                        Some(e) if ["jpg", "jpeg"].contains(&e.as_str()) => "image/jpeg",
                        Some(e) if ["gif"].contains(&e.as_str()) => "image/gif",
                        Some(e) if ["webp"].contains(&e.as_str()) => "image/webp",
                        Some(e) if ["mp4"].contains(&e.as_str()) => "video/mp4",
                        Some(e) if ["pdf"].contains(&e.as_str()) => "application/pdf",
                        _ => "application/octet-stream",
                    };
                    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    super::Attachment {
                        part_id: format!("part-out-{}-{i}", st.next_id),
                        mime: mime.into(),
                        size,
                        name: path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        width: 0,
                        height: 0,
                        path: p.clone(),
                    }
                })
                .collect();
            let request_id = st.next_id("req");
            let id = st.next_id("live-msg");
            let message = Message {
                id,
                thread_id: thread_id.clone(),
                addresses: addresses.to_vec(),
                body: body.to_owned(),
                date_ms: now_ms(),
                kind: MessageType::Outbox,
                read: true,
                sub_id,
                mms: addresses.len() > 1 || !attachment_paths.is_empty(),
                subject: String::new(),
                attachments,
                sender_name: String::new(),
                pending: true,
            };
            st.messages.push(message.clone());
            st.refresh_conversation(&thread_id);
            (request_id, message, new_thread)
        };
        self.emit(BackendEvent::MessageAdded {
            device_id: PHONE_ID.into(),
            message: message.clone(),
        })
        .await;
        if new_thread {
            self.emit(BackendEvent::ConversationsChanged {
                device_id: PHONE_ID.into(),
            })
            .await;
        }
        // The phone answers after a moment. A body containing "fail" fails.
        let me = self.clone();
        let fail = body.to_lowercase().contains("fail");
        let rid = request_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1400)).await;
            let updated = {
                let mut st = me.state.lock().await;
                let Some(m) = st.messages.iter_mut().find(|m| m.id == message.id) else {
                    return;
                };
                m.pending = false;
                m.kind = if fail {
                    MessageType::Failed
                } else {
                    MessageType::Sent
                };
                let m = m.clone();
                st.refresh_conversation(&m.thread_id);
                m
            };
            me.emit(BackendEvent::MessageAdded {
                device_id: PHONE_ID.into(),
                message: updated.clone(),
            })
            .await;
            me.emit(BackendEvent::MessageSendResult {
                device_id: PHONE_ID.into(),
                request_id: rid,
                ok: !fail,
                error: if fail {
                    "SmsManager: RESULT_ERROR_GENERIC_FAILURE".into()
                } else {
                    String::new()
                },
                message_id: updated.id,
            })
            .await;
            me.emit(BackendEvent::ConversationsChanged {
                device_id: PHONE_ID.into(),
            })
            .await;
        });
        Ok(request_id)
    }

    async fn mark_thread_read(&self, device_id: &str, thread_id: &str) -> Result<()> {
        let changed = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            let mut changed = false;
            for m in st
                .messages
                .iter_mut()
                .filter(|m| m.thread_id == thread_id && !m.read)
            {
                m.read = true;
                changed = true;
            }
            if changed {
                st.refresh_conversation(thread_id);
            }
            changed
        };
        if changed {
            self.emit(BackendEvent::ConversationsChanged {
                device_id: PHONE_ID.into(),
            })
            .await;
        }
        Ok(())
    }

    async fn request_attachment(&self, device_id: &str, part_id: &str) -> Result<String> {
        let (existing, dir, mime) = {
            let st = self.state.lock().await;
            st.require_phone(device_id)?;
            let att = st
                .messages
                .iter()
                .flat_map(|m| m.attachments.iter())
                .find(|a| a.part_id == part_id)
                .cloned()
                .ok_or_else(|| BackendError::Daemon("unknown attachment".into()))?;
            (att.path, st.dir.clone(), att.mime)
        };
        if !existing.is_empty() {
            return Ok(existing);
        }
        let me = self.clone();
        let part = part_id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(700)).await;
            let path = dir.join(format!("{part}.png"));
            let ok = if mime.starts_with("image/") {
                data::render_photo(&path, 1024, 768, 77, "image")
            } else {
                std::fs::write(&path, b"%PDF-1.4 mock attachment\n").is_ok()
            };
            let path_str = if ok {
                path.to_string_lossy().into_owned()
            } else {
                String::new()
            };
            {
                let mut st = me.state.lock().await;
                for a in st
                    .messages
                    .iter_mut()
                    .flat_map(|m| m.attachments.iter_mut())
                    .filter(|a| a.part_id == part)
                {
                    a.path = path_str.clone();
                }
            }
            me.emit(BackendEvent::AttachmentReady {
                device_id: PHONE_ID.into(),
                part_id: part,
                path: path_str,
            })
            .await;
        });
        Ok(String::new())
    }

    async fn refresh_messages(&self, device_id: &str) -> Result<()> {
        self.state.lock().await.require_phone(device_id)?;
        self.emit(BackendEvent::ConversationsChanged {
            device_id: PHONE_ID.into(),
        })
        .await;
        Ok(())
    }

    async fn search_messages(
        &self,
        device_id: &str,
        query: &str,
        limit: u32,
    ) -> Result<Vec<Message>> {
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        let q = query.to_lowercase();
        if q.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut hits: Vec<Message> = st
            .messages
            .iter()
            .filter(|m| m.body.to_lowercase().contains(&q))
            .cloned()
            .collect();
        hits.sort_by(|a, b| b.date_ms.cmp(&a.date_ms));
        if limit > 0 {
            hits.truncate(limit as usize);
        }
        Ok(hits)
    }

    // --- contacts ------------------------------------------------------------

    async fn get_contacts(&self, device_id: &str) -> Result<Vec<Contact>> {
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        Ok(st.contacts.clone())
    }

    async fn lookup_contact(&self, device_id: &str, address: &str) -> Result<Option<Contact>> {
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        Ok(st.contact_for(address).cloned())
    }

    async fn refresh_contacts(&self, device_id: &str) -> Result<()> {
        self.state.lock().await.require_phone(device_id)?;
        self.emit(BackendEvent::ContactsChanged {
            device_id: PHONE_ID.into(),
        })
        .await;
        Ok(())
    }

    // --- media ---------------------------------------------------------------

    async fn get_media_sessions(&self, device_id: &str) -> Result<Vec<MediaSession>> {
        let st = self.state.lock().await;
        if device_id == TABLET_ID {
            return Ok(Vec::new());
        }
        st.require_phone(device_id)?;
        Ok(st.sessions.clone())
    }

    async fn media_command(
        &self,
        device_id: &str,
        session_id: &str,
        action: MediaAction,
        position_ms: u64,
    ) -> Result<()> {
        info!(
            device_id,
            session_id,
            action = action.as_str(),
            position_ms,
            "mock: MediaCommand"
        );
        {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            let Some(cur) = st.sessions.first().cloned() else {
                return Err(BackendError::Daemon("no media session".into()));
            };
            let pos = cur.position_at(now_ms());
            match action {
                MediaAction::Play => {
                    let s = &mut st.sessions[0];
                    s.playing = true;
                    s.position_ms = pos;
                    s.position_ts_ms = now_ms();
                }
                MediaAction::Pause | MediaAction::Stop => {
                    let s = &mut st.sessions[0];
                    s.playing = false;
                    s.position_ms = if action == MediaAction::Stop { 0 } else { pos };
                    s.position_ts_ms = now_ms();
                }
                MediaAction::Toggle => {
                    let s = &mut st.sessions[0];
                    s.playing = !s.playing;
                    s.position_ms = pos;
                    s.position_ts_ms = now_ms();
                }
                MediaAction::Next => {
                    st.track_index += 1;
                    let s = st.make_session(cur.playing, 0);
                    st.sessions[0] = s;
                }
                MediaAction::Prev => {
                    if pos > 3000 {
                        let s = &mut st.sessions[0];
                        s.position_ms = 0;
                        s.position_ts_ms = now_ms();
                    } else {
                        st.track_index = st.track_index.saturating_sub(1);
                        let s = st.make_session(cur.playing, 0);
                        st.sessions[0] = s;
                    }
                }
                MediaAction::Seek => {
                    let s = &mut st.sessions[0];
                    s.position_ms = position_ms.min(s.duration_ms);
                    s.position_ts_ms = now_ms();
                }
            }
        }
        self.emit_sessions().await;
        Ok(())
    }

    async fn get_volumes(&self, device_id: &str) -> Result<Vec<Volume>> {
        let st = self.state.lock().await;
        if device_id == TABLET_ID {
            return Ok(vec![Volume {
                stream: "music".into(),
                level: 7,
                max: 15,
                muted: false,
            }]);
        }
        st.require_phone(device_id)?;
        Ok(st.volumes.clone())
    }

    async fn set_volume(&self, device_id: &str, stream: &str, level: u32) -> Result<()> {
        let volumes = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            let Some(v) = st.volumes.iter_mut().find(|v| v.stream == stream) else {
                return Err(BackendError::Daemon(format!("unknown stream {stream}")));
            };
            v.level = level.min(v.max);
            v.muted = level == 0;
            st.volumes.clone()
        };
        self.emit(BackendEvent::VolumesChanged {
            device_id: PHONE_ID.into(),
            volumes,
        })
        .await;
        Ok(())
    }

    // --- status --------------------------------------------------------------

    async fn set_dnd(&self, device_id: &str, filter: DndFilter) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            let d = st.device_mut(device_id)?;
            if !d.dnd_can_change {
                return Err(BackendError::Daemon(
                    "the phone has no notification-policy access".into(),
                ));
            }
            d.dnd_filter = filter;
        }
        self.emit_device(device_id).await;
        Ok(())
    }

    async fn ring_phone(&self, device_id: &str, start: bool) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            let d = st.device_mut(device_id)?;
            d.ringing = start;
        }
        self.emit_device(device_id).await;
        if start {
            // The phone stops by itself after a while (user hit Stop).
            let me = self.clone();
            let id = device_id.to_owned();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(20)).await;
                let still = {
                    let mut st = me.state.lock().await;
                    match st.device_mut(&id) {
                        Ok(d) if d.ringing => {
                            d.ringing = false;
                            true
                        }
                        _ => false,
                    }
                };
                if still {
                    me.emit_device(&id).await;
                }
            });
        }
        Ok(())
    }

    async fn send_clipboard(&self, device_id: &str, text: &str) -> Result<()> {
        info!(
            device_id,
            chars = text.chars().count(),
            "mock: SendClipboard"
        );
        self.state.lock().await.device_mut(device_id)?;
        Ok(())
    }

    // --- files ---------------------------------------------------------------

    async fn send_files(&self, device_id: &str, paths: &[String]) -> Result<String> {
        info!(device_id, ?paths, "mock: SendFiles");
        if paths.is_empty() {
            return Err(BackendError::Daemon("no files".into()));
        }
        let transfer = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            let files: Vec<TransferFile> = paths
                .iter()
                .map(|p| {
                    let path = PathBuf::from(p);
                    TransferFile {
                        name: path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| p.clone()),
                        size: std::fs::metadata(&path)
                            .map(|m| m.len())
                            .unwrap_or(1)
                            .max(1),
                        mime: String::new(),
                        bytes_done: 0,
                        path: p.clone(),
                        state: "offered".into(),
                    }
                })
                .collect();
            let total = files.iter().map(|f| f.size).sum();
            let t = Transfer {
                transfer_id: st.next_id("transfer"),
                direction: TransferDirection::Out,
                files,
                bytes_done: 0,
                bytes_total: total,
                state: TransferState::Running,
                error: String::new(),
                started_ms: now_ms(),
            };
            st.transfers.insert(0, t.clone());
            st.transfers.truncate(20);
            t
        };
        let id = transfer.transfer_id.clone();
        self.emit_transfer(transfer).await;
        Ok(id)
    }

    async fn cancel_transfer(&self, device_id: &str, transfer_id: &str) -> Result<()> {
        let transfer = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            let Some(t) = st
                .transfers
                .iter_mut()
                .find(|t| t.transfer_id == transfer_id)
            else {
                return Err(BackendError::Daemon("unknown transfer".into()));
            };
            if !t.state.is_active() {
                return Err(BackendError::Daemon("transfer already finished".into()));
            }
            t.state = TransferState::Cancelled;
            t.clone()
        };
        self.emit_transfer(transfer).await;
        Ok(())
    }

    async fn get_transfers(&self, device_id: &str) -> Result<Vec<Transfer>> {
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        Ok(st.transfers.clone())
    }

    // --- photos --------------------------------------------------------------

    async fn get_media_items(
        &self,
        device_id: &str,
        kind: MediaKind,
        limit: u32,
        before_ms: u64,
        album: &str,
    ) -> Result<MediaPage> {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        let limit = if limit == 0 { 60 } else { limit as usize };
        let matching: Vec<&MediaItem> = st
            .media
            .iter()
            .filter(|m| !st.deleted_media.contains(&m.id))
            .filter(|m| match kind {
                MediaKind::All => true,
                MediaKind::Image => m.kind == "image",
                MediaKind::Video => m.kind == "video",
                MediaKind::Screenshot => m.kind == "screenshot",
            })
            .filter(|m| album.is_empty() || m.album == album)
            .filter(|m| before_ms == 0 || m.date_ms < before_ms)
            .collect();
        let more = matching.len() > limit;
        Ok(MediaPage {
            items: matching.into_iter().take(limit).cloned().collect(),
            more,
        })
    }

    async fn request_thumbnail(&self, device_id: &str, id: &str, max_px: u32) -> Result<String> {
        let (item, dir) = {
            let st = self.state.lock().await;
            st.require_phone(device_id)?;
            let item = st
                .media
                .iter()
                .find(|m| m.id == id)
                .cloned()
                .ok_or_else(|| BackendError::Daemon("unknown media item".into()))?;
            (item, st.dir.clone())
        };
        if !item.thumb_path.is_empty() {
            return Ok(item.thumb_path);
        }
        let me = self.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            // Stagger a little so the lazy-loading path is visible.
            tokio::time::sleep(Duration::from_millis(80 + (item.date_ms % 7) * 40)).await;
            let path = dir.join(format!("thumb-{id}.png"));
            let max = max_px.clamp(64, 512);
            let (w, h) = if item.width >= item.height {
                (max, (max * item.height.max(1) / item.width.max(1)).max(1))
            } else {
                ((max * item.width.max(1) / item.height.max(1)).max(1), max)
            };
            let seed: u64 = id.bytes().map(u64::from).sum::<u64>() * 131 + item.date_ms % 1000;
            let ok = data::render_photo(&path, w, h, seed, &item.kind);
            let path_str = if ok {
                path.to_string_lossy().into_owned()
            } else {
                String::new()
            };
            {
                let mut st = me.state.lock().await;
                if let Some(m) = st.media.iter_mut().find(|m| m.id == id) {
                    m.thumb_path = path_str.clone();
                }
            }
            me.emit(BackendEvent::ThumbnailReady {
                device_id: PHONE_ID.into(),
                id,
                path: path_str,
            })
            .await;
        });
        Ok(String::new())
    }

    async fn fetch_media(&self, device_id: &str, id: &str) -> Result<String> {
        let (request_id, item, dir, cached) = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            let item = st
                .media
                .iter()
                .find(|m| m.id == id)
                .cloned()
                .ok_or_else(|| BackendError::Daemon("unknown media item".into()))?;
            let cached = st.fetched.get(id).cloned();
            (st.next_id("fetch"), item, st.dir.clone(), cached)
        };
        let me = self.clone();
        let rid = request_id.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            let path_str = match cached {
                Some(p) => p,
                None => {
                    tokio::time::sleep(Duration::from_millis(900)).await;
                    let ext = if item.is_video() { "mp4" } else { "png" };
                    let path = dir.join(format!("full-{id}.{ext}"));
                    let seed: u64 =
                        id.bytes().map(u64::from).sum::<u64>() * 131 + item.date_ms % 1000;
                    let ok = if item.is_video() {
                        // No real encoder here: a tiny placeholder file.
                        std::fs::write(&path, b"mock video").is_ok()
                    } else {
                        let (w, h) = if item.width >= item.height {
                            (1280, 1280 * item.height.max(1) / item.width.max(1))
                        } else {
                            (1280 * item.width.max(1) / item.height.max(1), 1280)
                        };
                        data::render_photo(&path, w, h, seed, &item.kind)
                    };
                    if ok {
                        let p = path.to_string_lossy().into_owned();
                        me.state.lock().await.fetched.insert(id.clone(), p.clone());
                        p
                    } else {
                        String::new()
                    }
                }
            };
            me.emit(BackendEvent::MediaFetched {
                device_id: PHONE_ID.into(),
                request_id: rid,
                id,
                path: path_str,
            })
            .await;
        });
        Ok(request_id)
    }

    async fn delete_media(&self, device_id: &str, ids: &[String]) -> Result<String> {
        info!(device_id, count = ids.len(), "mock: DeleteMedia");
        let request_id = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            st.next_id("delete")
        };
        let me = self.clone();
        let rid = request_id.clone();
        let ids = ids.to_vec();
        tokio::spawn(async move {
            // Android 14 without all-files access: the phone shows a system
            // confirmation first.
            tokio::time::sleep(Duration::from_millis(400)).await;
            me.emit(BackendEvent::MediaDeleted {
                device_id: PHONE_ID.into(),
                request_id: rid.clone(),
                deleted: Vec::new(),
                failed: Vec::new(),
                needs_confirmation: true,
            })
            .await;
            tokio::time::sleep(Duration::from_secs(3)).await;
            let (deleted, failed): (Vec<String>, Vec<String>) =
                ids.iter().cloned().partition(|id| !id.ends_with('7'));
            {
                let mut st = me.state.lock().await;
                for id in &deleted {
                    st.deleted_media.insert(id.clone());
                }
            }
            me.emit(BackendEvent::MediaDeleted {
                device_id: PHONE_ID.into(),
                request_id: rid,
                deleted,
                failed,
                needs_confirmation: false,
            })
            .await;
            me.emit(BackendEvent::MediaItemsChanged {
                device_id: PHONE_ID.into(),
            })
            .await;
        });
        Ok(request_id)
    }

    async fn get_albums(&self, device_id: &str) -> Result<Vec<String>> {
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        let mut albums: Vec<String> = st.media.iter().map(|m| m.album.clone()).collect();
        albums.sort();
        albums.dedup();
        Ok(albums)
    }

    async fn start_service(&self) -> Result<DaemonInfo> {
        self.daemon_info().await
    }
}
