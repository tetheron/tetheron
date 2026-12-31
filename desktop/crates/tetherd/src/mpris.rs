// SPDX-License-Identifier: GPL-3.0-or-later
//! One MPRIS player per connected phone with an active media session:
//! `org.mpris.MediaPlayer2.tether_<first 8 hex of the device id>` on its own
//! bus connection, mirroring the active session and forwarding commands as
//! `MediaCommand` (ADR-0013).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use tether_core::Core;
use tether_proto::v1::{self as pb};
use tracing::{debug, info, warn};
use zbus::object_server::SignalEmitter;
use zbus::Connection;
use zbus::{ObjectPath, OwnedVariant, Variant};

/// Object path every MPRIS player lives at.
pub const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
/// Desktop entry reported to applets.
pub const DESKTOP_ENTRY: &str = "org.tether.Tether";
/// A position jump larger than this emits `Seeked`.
const SEEK_JUMP_MS: u64 = 2000;

/// Mirrored state behind the interfaces.
#[derive(Clone, Debug, Default)]
pub struct PlayerState {
    /// Device id.
    pub device_id: String,
    /// Phone name (`Identity`).
    pub identity: String,
    /// Active session.
    pub session: Option<pb::MediaSession>,
    /// Cached album art path.
    pub art_path: String,
    /// Music stream `(level, max)`.
    pub volume: Option<(u32, u32)>,
}

impl PlayerState {
    /// Current position in microseconds as MPRIS wants it (the phone's
    /// number can be anything: no overflow).
    pub fn position_us(&self) -> i64 {
        i64::try_from(self.position_ms().saturating_mul(1000)).unwrap_or(i64::MAX)
    }

    /// Current position in milliseconds, extrapolated while playing.
    pub fn position_ms(&self) -> u64 {
        let Some(s) = &self.session else { return 0 };
        let mut pos = s.position_ms;
        if s.playing && s.position_ts_ms > 0 {
            let speed = if s.playback_speed.is_finite() && s.playback_speed > 0.0 {
                f64::from(s.playback_speed)
            } else {
                1.0
            };
            let elapsed = tether_core::now_ms().saturating_sub(s.position_ts_ms) as f64;
            pos = pos.saturating_add((elapsed * speed) as u64);
        }
        if s.duration_ms > 0 {
            pos = pos.min(s.duration_ms);
        }
        pos
    }

    fn playback_status(&self) -> &'static str {
        match &self.session {
            Some(s) if s.playing => "Playing",
            Some(_) => "Paused",
            None => "Stopped",
        }
    }

    fn track_id(&self) -> String {
        let raw = self.session.as_ref().map(|s| s.id.as_str()).unwrap_or("");
        format!("/org/tether/track/{}", hex::encode(raw.as_bytes()))
    }

    fn metadata(&self) -> HashMap<String, OwnedVariant> {
        let mut m = HashMap::new();
        let mut put = |k: &str, v: Variant<'_>| {
            if let Ok(v) = OwnedVariant::try_from(v) {
                m.insert(k.to_string(), v);
            }
        };
        let track = self.track_id();
        if let Ok(p) = ObjectPath::try_from(track.as_str()) {
            put("mpris:trackid", Variant::ObjectPath(p));
        }
        if let Some(s) = &self.session {
            if s.duration_ms > 0 {
                put("mpris:length", Variant::I64((s.duration_ms * 1000) as i64));
            }
            if !self.art_path.is_empty() {
                put(
                    "mpris:artUrl",
                    Variant::from(format!("file://{}", self.art_path)),
                );
            }
            put("xesam:title", Variant::from(s.title.clone()));
            if !s.artist.is_empty() {
                put("xesam:artist", Variant::from(vec![s.artist.clone()]));
            }
            if !s.album.is_empty() {
                put("xesam:album", Variant::from(s.album.clone()));
            }
        }
        m
    }
}

struct Shared {
    state: Mutex<PlayerState>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, PlayerState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// `org.mpris.MediaPlayer2`.
struct RootIface {
    shared: Arc<Shared>,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl RootIface {
    fn raise(&self) {}
    fn quit(&self) {}
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn identity(&self) -> String {
        self.shared.lock().identity.clone()
    }
    #[zbus(property)]
    fn desktop_entry(&self) -> String {
        DESKTOP_ENTRY.to_string()
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

/// `org.mpris.MediaPlayer2.Player`.
struct PlayerIface {
    core: Core,
    shared: Arc<Shared>,
}

impl PlayerIface {
    fn command(&self, action: pb::MediaAction, position_ms: u64) {
        let (device_id, session_id) = {
            let st = self.shared.lock();
            (
                st.device_id.clone(),
                st.session
                    .as_ref()
                    .map(|s| s.id.clone())
                    .unwrap_or_default(),
            )
        };
        if let Err(e) = self
            .core
            .media_command(&device_id, &session_id, action, position_ms)
        {
            debug!("MPRIS command {action:?} failed: {e}");
        }
    }
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl PlayerIface {
    fn next(&self) {
        self.command(pb::MediaAction::Next, 0);
    }
    fn previous(&self) {
        self.command(pb::MediaAction::Prev, 0);
    }
    fn pause(&self) {
        self.command(pb::MediaAction::Pause, 0);
    }
    fn play_pause(&self) {
        self.command(pb::MediaAction::Toggle, 0);
    }
    fn stop(&self) {
        self.command(pb::MediaAction::Stop, 0);
    }
    fn play(&self) {
        self.command(pb::MediaAction::Play, 0);
    }
    /// Offset in microseconds relative to the current position.
    fn seek(&self, offset: i64) {
        let now = i64::try_from(self.shared.lock().position_ms()).unwrap_or(i64::MAX);
        let pos = now.saturating_add(offset / 1000);
        self.command(pb::MediaAction::Seek, pos.max(0) as u64);
    }
    fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
        let current = self.shared.lock().track_id();
        if track_id.as_str() != current {
            debug!("SetPosition for stale track {track_id}; ignored");
            return;
        }
        self.command(pb::MediaAction::Seek, (position.max(0) / 1000) as u64);
    }
    fn open_uri(&self, _uri: String) {}

    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.shared.lock().playback_status().to_string()
    }
    #[zbus(property)]
    fn loop_status(&self) -> String {
        "None".to_string()
    }
    #[zbus(property)]
    fn set_loop_status(&mut self, _status: String) {}
    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn set_rate(&mut self, _rate: f64) {}
    #[zbus(property)]
    fn shuffle(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn set_shuffle(&mut self, _on: bool) {}
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedVariant> {
        self.shared.lock().metadata()
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        match self.shared.lock().volume {
            Some((level, max)) if max > 0 => f64::from(level) / f64::from(max),
            _ => 1.0,
        }
    }
    #[zbus(property)]
    fn set_volume(&mut self, v: f64) {
        let (device_id, max) = {
            let st = self.shared.lock();
            (st.device_id.clone(), st.volume.map(|(_, m)| m).unwrap_or(0))
        };
        if max == 0 {
            return;
        }
        let level = (v.clamp(0.0, 1.0) * f64::from(max)).round() as u32;
        if let Err(e) = self
            .core
            .set_phone_volume(&device_id, pb::VolumeStream::Music, level)
        {
            debug!("MPRIS volume failed: {e}");
        }
    }
    #[zbus(property)]
    fn position(&self) -> i64 {
        self.shared.lock().position_us()
    }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.shared
            .lock()
            .session
            .as_ref()
            .is_some_and(|s| s.can_next)
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.shared
            .lock()
            .session
            .as_ref()
            .is_some_and(|s| s.can_prev)
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        self.shared
            .lock()
            .session
            .as_ref()
            .is_some_and(|s| s.can_play || !s.playing)
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        self.shared
            .lock()
            .session
            .as_ref()
            .is_some_and(|s| s.can_pause || s.playing)
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.shared
            .lock()
            .session
            .as_ref()
            .is_some_and(|s| s.can_seek)
    }
    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;
}

struct Player {
    conn: Connection,
    shared: Arc<Shared>,
}

/// Owns the per-phone players.
#[derive(Default)]
pub struct MprisManager {
    players: tokio::sync::Mutex<HashMap<String, Player>>,
}

/// Bus name for a device.
pub fn bus_name_for(device_id: &str) -> String {
    format!(
        "org.mpris.MediaPlayer2.tether_{}",
        &device_id[..device_id.len().min(8)]
    )
}

impl MprisManager {
    /// Create, update or remove the player for `device_id` from a sessions snapshot.
    pub async fn update(
        &self,
        core: &Core,
        device_id: &str,
        identity: &str,
        sessions: &[pb::MediaSession],
        art: &HashMap<String, String>,
        volume: Option<(u32, u32)>,
    ) {
        let Some(active) = sessions.first() else {
            if let Err(e) = self.remove(device_id).await {
                warn!("MPRIS removal: {e}");
            }
            return;
        };
        let mut players = self.players.lock().await;
        let player = match players.get(device_id) {
            Some(p) => p,
            None => {
                let shared = Arc::new(Shared {
                    state: Mutex::new(PlayerState {
                        device_id: device_id.to_string(),
                        identity: identity.to_string(),
                        ..Default::default()
                    }),
                });
                let name = bus_name_for(device_id);
                let built = async {
                    zbus::connection::Builder::session()?
                        .name(name.as_str())?
                        .serve_at(
                            MPRIS_PATH,
                            RootIface {
                                shared: shared.clone(),
                            },
                        )?
                        .serve_at(
                            MPRIS_PATH,
                            PlayerIface {
                                core: core.clone(),
                                shared: shared.clone(),
                            },
                        )?
                        .build()
                        .await
                }
                .await;
                match built {
                    Ok(conn) => {
                        info!("MPRIS player {name} exported");
                        players
                            .entry(device_id.to_string())
                            .insert_entry(Player { conn, shared })
                            .into_mut()
                    }
                    Err(e) => {
                        warn!("cannot export MPRIS player {name}: {e}");
                        return;
                    }
                }
            }
        };
        let (status_changed, caps_changed, seeked) = {
            let mut st = player.shared.lock();
            let old_pos = st.position_ms();
            let old = st.session.take();
            st.identity = identity.to_string();
            st.art_path = art.get(&active.art_hash).cloned().unwrap_or_default();
            if volume.is_some() {
                st.volume = volume;
            }
            st.session = Some(active.clone());
            let new_pos = st.position_ms();
            let same_track = old
                .as_ref()
                .is_some_and(|o| o.id == active.id && o.title == active.title);
            let status_changed = old.as_ref().map(|o| o.playing) != Some(active.playing);
            let caps_changed = old.as_ref().is_none_or(|o| {
                (o.can_next, o.can_prev, o.can_play, o.can_pause, o.can_seek)
                    != (
                        active.can_next,
                        active.can_prev,
                        active.can_play,
                        active.can_pause,
                        active.can_seek,
                    )
            });
            let seeked = same_track && new_pos.abs_diff(old_pos) > SEEK_JUMP_MS;
            (status_changed, caps_changed, seeked)
        };
        if let Ok(iface) = player
            .conn
            .object_server()
            .interface::<_, PlayerIface>(MPRIS_PATH)
            .await
        {
            let em = iface.signal_emitter();
            let g = iface.get().await;
            let _ = g.metadata_changed(em).await;
            if status_changed {
                let _ = g.playback_status_changed(em).await;
            }
            if caps_changed {
                let _ = g.can_go_next_changed(em).await;
                let _ = g.can_go_previous_changed(em).await;
                let _ = g.can_play_changed(em).await;
                let _ = g.can_pause_changed(em).await;
                let _ = g.can_seek_changed(em).await;
            }
            if volume.is_some() {
                let _ = g.volume_changed(em).await;
            }
            if seeked {
                let pos = player.shared.lock().position_us();
                let _ = PlayerIface::seeked(em, pos).await;
            }
        }
        if let Ok(root) = player
            .conn
            .object_server()
            .interface::<_, RootIface>(MPRIS_PATH)
            .await
        {
            let _ = root
                .get()
                .await
                .identity_changed(root.signal_emitter())
                .await;
        }
    }

    /// Music volume changed.
    pub async fn update_volume(&self, device_id: &str, volume: (u32, u32)) {
        let players = self.players.lock().await;
        let Some(player) = players.get(device_id) else {
            return;
        };
        player.shared.lock().volume = Some(volume);
        if let Ok(iface) = player
            .conn
            .object_server()
            .interface::<_, PlayerIface>(MPRIS_PATH)
            .await
        {
            let _ = iface
                .get()
                .await
                .volume_changed(iface.signal_emitter())
                .await;
        }
    }

    /// Withdraw the player (releases the bus name).
    pub async fn remove(&self, device_id: &str) -> zbus::Result<()> {
        let player = self.players.lock().await.remove(device_id);
        if let Some(p) = player {
            info!("MPRIS player {} withdrawn", bus_name_for(device_id));
            p.conn.close().await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_extrapolates_only_while_playing() {
        let now = tether_core::now_ms();
        let mut st = PlayerState {
            session: Some(pb::MediaSession {
                id: "s".into(),
                playing: true,
                position_ms: 10_000,
                position_ts_ms: now - 5_000,
                duration_ms: 12_000,
                playback_speed: 1.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(st.position_ms(), 12_000, "clamped to duration");
        st.session.as_mut().unwrap().duration_ms = 0;
        let p = st.position_ms();
        assert!((14_900..=15_200).contains(&p), "{p}");
        st.session.as_mut().unwrap().playing = false;
        assert_eq!(st.position_ms(), 10_000);
        assert_eq!(st.playback_status(), "Paused");
        let md = st.metadata();
        assert!(md.contains_key("mpris:trackid"));
        assert_eq!(
            bus_name_for(&"ab".repeat(32)),
            "org.mpris.MediaPlayer2.tether_abababab"
        );
    }
}
