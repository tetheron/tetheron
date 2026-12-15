// SPDX-License-Identifier: GPL-3.0-or-later
//! Media sessions and phone volume: latest snapshot per device, album art
//! via `BlobRequest`, D-Bus signals and the MPRIS player.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use tether_i18n::gettext;
use tether_proto::v1::{self as pb};
use tracing::{debug, warn};

use super::{device_signal, lock, DeviceState, Features};
use crate::dbus::dicts::{media_session_dict, volume_tuples, Dict};
use crate::dbus::short_id;

/// Latest media state of one device.
#[derive(Default)]
pub struct MediaState {
    /// Sessions, first = active.
    pub sessions: Vec<pb::MediaSession>,
    /// Album art hash → cached path.
    pub art: HashMap<String, String>,
    /// Volume levels.
    pub volumes: Vec<pb::VolumeLevel>,
}

/// `VolumeStream` as the D-Bus string.
pub fn volume_stream_str(v: i32) -> &'static str {
    match pb::VolumeStream::try_from(v) {
        Ok(pb::VolumeStream::Music) => "music",
        Ok(pb::VolumeStream::Ring) => "ring",
        Ok(pb::VolumeStream::Call) => "call",
        Ok(pb::VolumeStream::Notification) => "notification",
        Ok(pb::VolumeStream::Alarm) => "alarm",
        _ => "unknown",
    }
}

/// Parse the D-Bus stream name.
pub fn volume_stream_from_str(s: &str) -> Option<pb::VolumeStream> {
    Some(match s {
        "music" => pb::VolumeStream::Music,
        "ring" => pb::VolumeStream::Ring,
        "call" => pb::VolumeStream::Call,
        "notification" => pb::VolumeStream::Notification,
        "alarm" => pb::VolumeStream::Alarm,
        _ => return None,
    })
}

/// Parse the D-Bus media action.
pub fn media_action_from_str(s: &str) -> Option<pb::MediaAction> {
    Some(match s {
        "play" => pb::MediaAction::Play,
        "pause" => pb::MediaAction::Pause,
        "toggle" => pb::MediaAction::Toggle,
        "next" => pb::MediaAction::Next,
        "prev" | "previous" => pb::MediaAction::Prev,
        "stop" => pb::MediaAction::Stop,
        "seek" => pb::MediaAction::Seek,
        _ => return None,
    })
}

impl Features {
    fn session_dicts(&self, dev: &DeviceState) -> Vec<Dict> {
        let st = lock(&dev.media);
        st.sessions
            .iter()
            .map(|s| {
                let art = st.art.get(&s.art_hash).cloned().unwrap_or_default();
                media_session_dict(s, &art)
            })
            .collect()
    }

    async fn publish_media(&self, dev: &Arc<DeviceState>) {
        let dicts = self.session_dicts(dev);
        device_signal!(self, &dev.id, media_sessions_changed(dicts));
        let (sessions, art, volume) = {
            let st = lock(&dev.media);
            let music = st
                .volumes
                .iter()
                .find(|v| v.stream == pb::VolumeStream::Music as i32)
                .map(|v| (v.level, v.max));
            (st.sessions.clone(), st.art.clone(), music)
        };
        let name = self
            .ctx
            .core
            .device(&dev.id)
            .map(|d| d.name)
            // Translators: name of the media player of a phone whose name is not known.
            .unwrap_or_else(|| gettext("Phone"));
        self.mpris
            .update(&self.ctx.core, &dev.id, &name, &sessions, &art, volume)
            .await;
    }

    /// `MediaSessions` snapshot.
    pub async fn on_media_sessions(&self, dev: &Arc<DeviceState>, m: &pb::MediaSessions) {
        let mut missing = Vec::new();
        {
            let mut st = lock(&dev.media);
            st.sessions = m.sessions.clone();
            let hashes: Vec<String> = st
                .sessions
                .iter()
                .map(|s| s.art_hash.clone())
                .filter(|h| !h.is_empty())
                .collect();
            st.art.retain(|h, _| hashes.contains(h));
            for h in hashes {
                if !st.art.contains_key(&h) {
                    missing.push(h);
                }
            }
        }
        for h in missing {
            match self.ctx.core.request_blob(&dev.id, &h) {
                Ok(Some(p)) => {
                    lock(&dev.media)
                        .art
                        .insert(h, p.to_string_lossy().into_owned());
                }
                Ok(None) => debug!(
                    "album art {} requested from {}",
                    short_id(&h),
                    short_id(&dev.id)
                ),
                Err(e) => debug!("album art {}: {e}", short_id(&h)),
            }
        }
        self.publish_media(dev).await;
    }

    /// A blob arrived; attach it to sessions waiting for art.
    pub async fn media_on_blob_received(&self, hash: &str, path: &Path) {
        let devices: Vec<Arc<DeviceState>> = {
            let map = lock(&self.devices);
            map.values().cloned().collect()
        };
        for dev in devices {
            let wanted = {
                let mut st = lock(&dev.media);
                if st.sessions.iter().any(|s| s.art_hash == hash) {
                    st.art
                        .insert(hash.to_string(), path.to_string_lossy().into_owned());
                    true
                } else {
                    false
                }
            };
            if wanted {
                self.publish_media(&dev).await;
            }
        }
    }

    /// `PhoneVolume` snapshot.
    pub async fn on_phone_volume(&self, dev: &Arc<DeviceState>, v: &pb::PhoneVolume) {
        lock(&dev.media).volumes = v.streams.clone();
        device_signal!(self, &dev.id, volumes_changed(volume_tuples(&v.streams)));
        let music = v
            .streams
            .iter()
            .find(|l| l.stream == pb::VolumeStream::Music as i32)
            .map(|l| (l.level, l.max));
        if let Some(vol) = music {
            self.mpris.update_volume(&dev.id, vol).await;
        }
    }

    /// Current sessions as dicts.
    pub fn media_sessions(&self, dev: &DeviceState) -> Vec<Dict> {
        self.session_dicts(dev)
    }

    /// Current volumes as tuples.
    pub fn volumes(&self, dev: &DeviceState) -> Vec<(String, u32, u32, bool)> {
        volume_tuples(&lock(&dev.media).volumes)
    }

    /// `MediaCommand`.
    pub fn media_command(
        &self,
        dev: &DeviceState,
        session_id: &str,
        action: &str,
        position_ms: u64,
    ) -> anyhow::Result<()> {
        let action = media_action_from_str(action)
            .ok_or_else(|| anyhow::anyhow!("unknown action {action:?}"))?;
        let session_id = if session_id.is_empty() {
            lock(&dev.media)
                .sessions
                .first()
                .map(|s| s.id.clone())
                .unwrap_or_default()
        } else {
            session_id.to_string()
        };
        self.ctx
            .core
            .media_command(&dev.id, &session_id, action, position_ms)?;
        Ok(())
    }

    /// `SetPhoneVolume`.
    pub fn set_volume(&self, dev: &DeviceState, stream: &str, level: u32) -> anyhow::Result<()> {
        let stream = volume_stream_from_str(stream)
            .ok_or_else(|| anyhow::anyhow!("unknown stream {stream:?}"))?;
        self.ctx.core.set_phone_volume(&dev.id, stream, level)?;
        Ok(())
    }

    /// Clear sessions and withdraw the MPRIS player.
    pub async fn media_on_disconnected(&self, dev: &Arc<DeviceState>) {
        let had = {
            let mut st = lock(&dev.media);
            let had = !st.sessions.is_empty();
            st.sessions.clear();
            had
        };
        if had {
            device_signal!(self, &dev.id, media_sessions_changed(Vec::<Dict>::new()));
        }
        if let Err(e) = self.mpris.remove(&dev.id).await {
            warn!("MPRIS player removal: {e}");
        }
    }
}
