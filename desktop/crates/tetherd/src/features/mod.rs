// SPDX-License-Identifier: GPL-3.0-or-later
//! Milestone 2, 3 and 4 features on top of the protocol core: per-device SQLite
//! cache, sync orchestration, MPRIS, desktop notifications and the state the
//! D-Bus interfaces read. Each submodule is an `impl Features` block; the
//! bridge forwards every core event to [`Features::handle`].

pub mod apps;
pub mod audio;
pub mod bt;
pub mod calllog;
pub mod calls;
pub mod contacts;
pub mod dnd_sync;
pub mod enhance;
pub mod files;
pub mod media;
pub mod messages;
pub mod misc;
pub mod phone_audio;
pub mod photos;
pub mod update;
pub mod vcard;
pub mod webcam;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use tether_core::{Core, Device, Event, Paths, StreamDirection};
use tracing::{debug, info, warn};
use zbus::object_server::InterfaceRef;
use zbus::Connection;

use crate::bluetooth::BtManager;
use crate::config::ConfigStore;
use crate::db::Db;
use crate::dbus::daemon::DaemonIface;
use crate::dbus::device::DeviceIface;
use crate::dbus::{device_path, short_id};
use crate::mpris::MprisManager;
use crate::notify::NotificationMirror;

/// Everything the features need from the daemon.
pub struct FeatureCtx {
    /// Protocol core.
    pub core: Core,
    /// Session bus connection (for signals and property changes).
    pub conn: Connection,
    /// Daemon configuration.
    pub config: Arc<ConfigStore>,
    /// Desktop notifications, if a server exists.
    pub mirror: Option<Arc<NotificationMirror>>,
    /// XDG directories.
    pub paths: Paths,
    /// BlueZ client (an "unavailable" manager when BlueZ is missing).
    pub bt: Arc<BtManager>,
}

/// Per-device state: the cache database plus in-memory feature state.
pub struct DeviceState {
    /// Device id.
    pub id: String,
    /// `$XDG_DATA_HOME/tether/devices/<id>/cache.db`.
    pub db: Mutex<Db>,
    /// `$XDG_CACHE_HOME/tether/devices/<id>`.
    pub cache_dir: PathBuf,
    /// Message sync bookkeeping.
    pub messages: Mutex<messages::MessagesState>,
    /// Contact lookup index.
    pub contacts: Mutex<contacts::ContactsIndex>,
    /// Media sessions and volumes.
    pub media: Mutex<media::MediaState>,
    /// DND, connectivity, ring, clipboard.
    pub misc: Mutex<misc::MiscState>,
    /// File transfers.
    pub files: Mutex<files::FilesState>,
    /// Gallery index bookkeeping.
    pub photos: Mutex<photos::PhotosState>,
    /// Calls, call log sync, Bluetooth and audio routing state.
    pub calls: Mutex<calls::CallsState>,
    /// Serialises audio routing changes.
    pub audio_lock: tokio::sync::Mutex<()>,
    /// Enhanced tier (adb link, shell helper).
    pub enhance: Mutex<enhance::EnhanceState>,
    /// Serialises helper start/stop decisions.
    pub enhance_lock: tokio::sync::Mutex<()>,
    /// App list icon fetching.
    pub apps: Mutex<apps::AppsState>,
    /// Phone audio capture.
    pub phone_audio: Mutex<phone_audio::PhoneAudioState>,
    /// Serialises capture start/stop decisions.
    pub phone_audio_lock: tokio::sync::Mutex<()>,
    /// Phone as webcam.
    pub webcam: Mutex<webcam::WebcamState>,
    /// Serialises camera start/stop decisions.
    pub webcam_lock: tokio::sync::Mutex<()>,
}

impl DeviceState {
    /// Lock the database.
    pub fn db(&self) -> MutexGuard<'_, Db> {
        self.db.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// Subdirectory of the cache (created on demand).
    pub fn cache_subdir(&self, name: &str) -> PathBuf {
        let p = self.cache_dir.join(name);
        if let Err(e) = std::fs::create_dir_all(&p) {
            warn!("cannot create {}: {e}", p.display());
        }
        p
    }
}

/// Lock a feature mutex, recovering from poisoning.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// All feature state, shared between the bridge and the D-Bus interfaces.
pub struct Features {
    /// Daemon handles.
    pub ctx: FeatureCtx,
    devices: Mutex<HashMap<String, Arc<DeviceState>>>,
    /// MPRIS players.
    pub mpris: MprisManager,
    /// Ringtone and media pause shared by all phones.
    pub call_ui: tokio::sync::Mutex<calls::CallUi>,
    /// adb servers, Wireless debugging pairing and linking (enhanced tier).
    pub enhance: enhance::Enhance,
    /// The machine's virtual camera (phone as webcam).
    pub webcam: webcam::Machine,
    /// Do-not-disturb sync with the desktop's own switch.
    pub dnd_sync: dnd_sync::DndSync,
    /// Update check.
    pub update: update::Updater,
    me: Weak<Features>,
}

/// Emit a `org.tether.Device1` signal on a device object.
macro_rules! device_signal {
    ($features:expr, $id:expr, $method:ident ( $($arg:expr),* $(,)? )) => {{
        if let Some(iface) = $features.iface($id).await {
            use crate::dbus::device::DeviceIfaceSignals;
            if let Err(e) = iface.$method($($arg),*).await {
                tracing::warn!("{} signal: {e}", stringify!($method));
            }
        }
    }};
}
pub(crate) use device_signal;

/// Emit `PropertiesChanged` for one or more `org.tether.Device1` properties.
macro_rules! device_props_changed {
    ($features:expr, $id:expr, $($method:ident),+ $(,)?) => {{
        if let Some(iface) = $features.iface($id).await {
            let g = iface.get().await;
            let em = iface.signal_emitter();
            $( if let Err(e) = g.$method(em).await {
                tracing::warn!("PropertiesChanged {}: {e}", stringify!($method));
            } )+
        }
    }};
}
pub(crate) use device_props_changed;

impl Features {
    /// Create the feature layer.
    pub fn new(ctx: FeatureCtx) -> Arc<Self> {
        let dnd_sync = dnd_sync::DndSync::new(ctx.conn.clone(), ctx.config.get().dnd_sync);
        let update = update::Updater::new(&ctx.paths.cache_dir, ctx.config.get().update_check);
        Arc::new_cyclic(|me| Self {
            ctx,
            devices: Mutex::new(HashMap::new()),
            mpris: MprisManager::default(),
            call_ui: tokio::sync::Mutex::new(calls::CallUi::default()),
            enhance: enhance::Enhance::default(),
            webcam: webcam::Machine::default(),
            dnd_sync,
            update,
            me: me.clone(),
        })
    }

    /// Owning handle to self (for timers spawned by feature methods).
    // `Features::new` returns the only owner, and `&self` proves it is alive.
    #[allow(clippy::expect_used)]
    pub(crate) fn clone_arc(&self) -> Arc<Self> {
        self.me
            .upgrade()
            .expect("Features is always held in an Arc while running")
    }

    /// Per-device state, opening the cache database on first use.
    pub fn device(&self, id: &str) -> anyhow::Result<Arc<DeviceState>> {
        if !tether_core::pairing::is_device_id(id) {
            anyhow::bail!("invalid device id");
        }
        let mut map = lock(&self.devices);
        if let Some(d) = map.get(id) {
            return Ok(d.clone());
        }
        let db_path = self
            .ctx
            .paths
            .data_dir
            .join("devices")
            .join(id)
            .join("cache.db");
        let db = Db::open(&db_path)?;
        let cache_dir = self.ctx.paths.cache_dir.join("devices").join(id);
        std::fs::create_dir_all(&cache_dir)?;
        let webcam = webcam::WebcamState::load(&cache_dir);
        let files = files::FilesState::load(&db);
        let contacts = contacts::ContactsIndex::build(&db);
        info!("opened cache for {} at {}", &id[..8], db_path.display());
        let dev = Arc::new(DeviceState {
            id: id.to_string(),
            db: Mutex::new(db),
            cache_dir,
            messages: Mutex::new(messages::MessagesState::default()),
            contacts: Mutex::new(contacts),
            media: Mutex::new(media::MediaState::default()),
            misc: Mutex::new(misc::MiscState::default()),
            files: Mutex::new(files),
            photos: Mutex::new(photos::PhotosState::default()),
            calls: Mutex::new(calls::CallsState::default()),
            audio_lock: tokio::sync::Mutex::new(()),
            enhance: Mutex::new(enhance::EnhanceState::default()),
            enhance_lock: tokio::sync::Mutex::new(()),
            apps: Mutex::new(apps::AppsState::default()),
            phone_audio: Mutex::new(phone_audio::PhoneAudioState::default()),
            phone_audio_lock: tokio::sync::Mutex::new(()),
            webcam: Mutex::new(webcam),
            webcam_lock: tokio::sync::Mutex::new(()),
        });
        map.insert(id.to_string(), dev.clone());
        Ok(dev)
    }

    /// Per-device state if it is already open.
    pub fn device_if_open(&self, id: &str) -> Option<Arc<DeviceState>> {
        lock(&self.devices).get(id).cloned()
    }

    /// `org.tether.Device1` object of a device, if exported.
    pub(crate) async fn iface(&self, id: &str) -> Option<InterfaceRef<DeviceIface>> {
        self.ctx
            .conn
            .object_server()
            .interface::<_, DeviceIface>(device_path(id))
            .await
            .ok()
    }

    /// `org.tether.Daemon1` object.
    pub(crate) async fn daemon_iface(&self) -> Option<InterfaceRef<DaemonIface>> {
        self.ctx
            .conn
            .object_server()
            .interface::<_, DaemonIface>(crate::dbus::DAEMON_PATH)
            .await
            .ok()
    }

    /// Whether `id` is a connected, paired peer that announced `capability`.
    pub fn active(&self, id: &str, capability: &str) -> bool {
        self.ctx
            .core
            .device(id)
            .is_some_and(|d| d.paired && d.connected)
            && self.ctx.core.peer_has_capability(id, capability)
    }

    /// Device snapshot transitions: start syncs on connect, clear volatile
    /// state on disconnect.
    pub async fn on_device_changed(&self, prev: Option<&Device>, cur: &Device) {
        let was_up = prev.is_some_and(|p| p.connected && p.paired);
        let is_up = cur.connected && cur.paired;
        if is_up && !was_up {
            self.on_connected(cur).await;
        } else if was_up && !is_up {
            self.on_disconnected(&cur.id).await;
        }
    }

    async fn on_connected(&self, dev: &Device) {
        let state = match self.device(&dev.id) {
            Ok(s) => s,
            Err(e) => {
                warn!("cannot open cache for {}: {e:#}", dev.short_id());
                return;
            }
        };
        let cfg = self.ctx.config.get().device(&dev.id);
        info!(
            "{} connected with capabilities {:?}",
            dev.name, dev.capabilities
        );
        // Gate on the live session's Hello (the phone advertises per connection,
        // depending on granted permissions), never on a cached record.
        if cfg.sync_messages && self.active(&dev.id, "messages") {
            self.start_messages_sync(&state).await;
        }
        if cfg.sync_contacts && self.active(&dev.id, "contacts") {
            self.start_contacts_sync(&state).await;
        }
        self.photos_on_connected(&state).await;
        self.calls_on_connected(&state).await;
        self.clone_arc().enhance_on_connected(&state).await;
        self.apps_request(&state);
    }

    async fn on_disconnected(&self, id: &str) {
        let Some(state) = self.device_if_open(id) else {
            return;
        };
        debug!("{} disconnected; clearing volatile feature state", &id[..8]);
        self.messages_on_disconnected(&state).await;
        self.media_on_disconnected(&state).await;
        self.misc_on_disconnected(&state).await;
        self.files_on_disconnected(&state).await;
        self.photos_on_disconnected(&state).await;
        self.calls_on_disconnected(&state).await;
        self.clone_arc().enhance_on_disconnected(&state).await;
        self.apps_on_disconnected(&state);
    }

    /// Route a core event to the feature that owns it.
    pub async fn handle(&self, ev: &Event) {
        let device_id = match ev {
            Event::ConversationList { device_id, .. }
            | Event::Messages { device_id, .. }
            | Event::MessageEvent { device_id, .. }
            | Event::SendMessageResult { device_id, .. }
            | Event::ContactsDelta { device_id, .. }
            | Event::ContactsChanged { device_id }
            | Event::MediaSessions { device_id, .. }
            | Event::PhoneVolume { device_id, .. }
            | Event::DndState { device_id, .. }
            | Event::Connectivity { device_id, .. }
            | Event::ClipboardReceived { device_id, .. }
            | Event::ShareReceived { device_id, .. }
            | Event::FileOffered { device_id, .. }
            | Event::FileAccepted { device_id, .. }
            | Event::MediaItems { device_id, .. }
            | Event::Thumbnail { device_id, .. }
            | Event::MediaDeleteResult { device_id, .. }
            | Event::MediaChanged { device_id }
            | Event::StreamStarted { device_id, .. }
            | Event::StreamProgress { device_id, .. }
            | Event::StreamFinished { device_id, .. }
            | Event::TransferProgress { device_id, .. }
            | Event::TransferCancelled { device_id, .. }
            | Event::CallState { device_id, .. }
            | Event::CallCommandResult { device_id, .. }
            | Event::CallLog { device_id, .. }
            | Event::CallLogChanged { device_id, .. }
            | Event::BtIdentity { device_id, .. }
            | Event::AdbLink { device_id, .. }
            | Event::AdbWifiState { device_id, .. }
            | Event::AppList { device_id, .. }
            | Event::AppListChanged { device_id } => device_id.clone(),
            Event::BlobReceived { hash, path } => {
                self.media_on_blob_received(hash, path).await;
                self.calls_on_blob_received(hash, path).await;
                self.apps_on_blob_received(hash).await;
                return;
            }
            _ => return,
        };
        let dev = match self.device(&device_id) {
            Ok(d) => d,
            Err(e) => {
                warn!("cannot open cache for {}: {e:#}", short_id(&device_id));
                return;
            }
        };
        match ev {
            Event::ConversationList { list, .. } => self.on_conversation_list(&dev, list).await,
            Event::Messages { messages, .. } => self.on_messages(&dev, messages).await,
            Event::MessageEvent { event, .. } => self.on_message_event(&dev, event).await,
            Event::SendMessageResult { result, .. } => self.on_send_result(&dev, result).await,
            Event::ContactsDelta { delta, .. } => self.on_contacts_delta(&dev, delta).await,
            Event::ContactsChanged { .. } => self.start_contacts_sync(&dev).await,
            Event::MediaSessions { sessions, .. } => self.on_media_sessions(&dev, sessions).await,
            Event::PhoneVolume { volume, .. } => self.on_phone_volume(&dev, volume).await,
            Event::DndState { state, .. } => self.on_dnd_state(&dev, state).await,
            Event::Connectivity { info, .. } => self.on_connectivity(&dev, info).await,
            Event::ClipboardReceived { clipboard, .. } => self.on_clipboard(&dev, clipboard).await,
            Event::ShareReceived { share, .. } => self.on_share(&dev, share).await,
            Event::FileOffered { offer, .. } => self.on_file_offered(&dev, offer).await,
            Event::FileAccepted { accept, .. } => self.on_file_accepted(&dev, accept).await,
            Event::MediaItems { items, .. } => self.on_media_items(&dev, items).await,
            Event::Thumbnail { thumbnail, .. } => self.on_thumbnail(&dev, thumbnail).await,
            Event::MediaDeleteResult { result, .. } => {
                self.on_media_delete_result(&dev, result).await
            }
            Event::MediaChanged { .. } => self.on_media_changed(&dev).await,
            Event::CallState { state, .. } => {
                self.on_call_state(&dev, state).await;
                // Phone audio capture pauses while a call exists.
                self.clone_arc().phone_audio_refresh(&dev).await;
            }
            Event::AppList { list, .. } => self.clone_arc().on_app_list(&dev, list).await,
            Event::AppListChanged { .. } => self.on_app_list_changed(&dev),
            Event::CallCommandResult { result, .. } => {
                self.on_call_command_result(&dev, result).await
            }
            Event::CallLog { log, .. } => self.on_call_log(&dev, log).await,
            Event::CallLogChanged { changed, .. } => self.on_call_log_changed(&dev, changed).await,
            Event::BtIdentity { identity, .. } => self.on_bt_identity(&dev, identity).await,
            Event::AdbLink { token, .. } => self.clone_arc().on_adb_link(&dev, token).await,
            Event::AdbWifiState { state, .. } => {
                self.clone_arc().on_adb_wifi_state(&dev, state).await
            }
            Event::StreamStarted {
                ref_id,
                index,
                direction,
                size,
                ..
            } => {
                if *direction == StreamDirection::In
                    && self.photos_on_stream_progress(&dev, ref_id, 0)
                {
                    return;
                }
                self.files_on_stream_started(&dev, ref_id, *index, *direction, *size)
                    .await
            }
            Event::StreamProgress {
                ref_id,
                index,
                direction,
                bytes,
                total,
                ..
            } => {
                if *direction == StreamDirection::In
                    && self.photos_on_stream_progress(&dev, ref_id, *bytes)
                {
                    return;
                }
                self.files_on_stream_progress(&dev, ref_id, *index, *direction, *bytes, *total)
                    .await
            }
            Event::StreamFinished {
                ref_id,
                index,
                direction,
                path,
                error,
                ..
            } => {
                if *direction == StreamDirection::In {
                    if self
                        .messages_on_stream_finished(
                            &dev,
                            ref_id,
                            path.as_deref(),
                            error.as_deref(),
                        )
                        .await
                    {
                        return;
                    }
                    if self
                        .photos_on_stream_finished(&dev, ref_id, path.as_deref(), error.as_deref())
                        .await
                    {
                        return;
                    }
                }
                self.files_on_stream_finished(
                    &dev,
                    ref_id,
                    *index,
                    *direction,
                    path.as_deref(),
                    error.as_deref(),
                )
                .await
            }
            Event::TransferProgress {
                ref_id,
                index,
                bytes,
                ..
            } => {
                self.files_on_peer_progress(&dev, ref_id, *index, *bytes)
                    .await
            }
            Event::TransferCancelled {
                ref_id,
                index,
                reason,
                ..
            } => {
                if self.messages_on_transfer_cancelled(&dev, ref_id).await {
                    return;
                }
                if self
                    .photos_on_transfer_cancelled(&dev, ref_id, reason)
                    .await
                {
                    return;
                }
                self.files_on_transfer_cancelled(&dev, ref_id, *index, reason)
                    .await
            }
            _ => {}
        }
    }
}

/// Guess a mime type from a file extension (small built-in table; no external crate).
pub fn mime_for_name(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "3gp" => "video/3gpp",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "html" | "htm" => "text/html",
        "csv" => "text/csv",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        "7z" => "application/x-7z-compressed",
        "apk" => "application/vnd.android.package-archive",
        "vcf" => "text/vcard",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        _ => "application/octet-stream",
    }
}

/// File extension for a mime type (inverse of [`mime_for_name`] for common types).
pub fn extension_for_mime(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/heic" => "heic",
        "image/bmp" => "bmp",
        "video/mp4" => "mp4",
        "video/3gpp" => "3gp",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        "audio/ogg" => "ogg",
        "audio/amr" => "amr",
        "audio/wav" | "audio/x-wav" => "wav",
        "text/plain" => "txt",
        "text/x-vcard" | "text/vcard" => "vcf",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "application/smil" | "application/smil+xml" => "smil",
        _ => "bin",
    }
}
