// SPDX-License-Identifier: GPL-3.0-or-later
//! Device info, battery, notifications and blob handling.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use tether_proto::v1::envelope::Msg;
use tether_proto::v1::{self as pb, NotificationPosted, NotificationRemoved};
use tracing::{debug, warn};

use super::Inner;
use crate::blobs::{is_hash, mime_for_path};
use crate::device::{BatteryState, DeviceInfoState, Event, Notification};
use crate::pairing::short_id;
use crate::session::SessionHandle;

/// How long a notification waits for its icon before being emitted without it.
const ICON_WAIT: Duration = Duration::from_millis(1500);

impl Inner {
    pub(crate) fn on_device_info(&self, s: &Arc<SessionHandle>, info: pb::DeviceInfo) {
        let id = &s.peer.device_id;
        let mut st = self.lock();
        if let Some(rec) = st.devices.record_mut(id) {
            rec.device.info = Some(DeviceInfoState {
                model: info.model,
                manufacturer: info.manufacturer,
                os_version: info.os_version,
                sdk_int: info.sdk_int,
                phone_number: info.phone_number,
            });
        }
        st.devices.changed(id);
    }

    pub(crate) fn on_battery(&self, s: &Arc<SessionHandle>, b: pb::Battery) {
        let id = &s.peer.device_id;
        let mut st = self.lock();
        if let Some(rec) = st.devices.record_mut(id) {
            rec.device.battery = Some(BatteryState {
                level: b.level.min(100),
                charging: b.charging,
                low: b.low,
            });
        }
        st.devices.changed(id);
    }

    pub(crate) fn on_notification_posted(
        self: &Arc<Self>,
        s: &Arc<SessionHandle>,
        n: NotificationPosted,
    ) {
        let id = s.peer.device_id.clone();
        if n.key.is_empty() {
            warn!("notification without key from {}; ignoring", short_id(&id));
            return;
        }
        let key = n.key.clone();
        let mut st = self.lock();
        let mut missing: HashSet<String> = HashSet::new();
        let mut resolve = |hash: &str| -> Option<std::path::PathBuf> {
            if hash.is_empty() {
                return None;
            }
            if !is_hash(hash) {
                debug!("ignoring malformed blob hash {hash:?}");
                return None;
            }
            if let Some(p) = self.blobs.get(hash) {
                return Some(p);
            }
            missing.insert(hash.to_string());
            None
        };
        let icon_path = resolve(&n.icon_hash);
        let app_icon_path = resolve(&n.app_icon_hash);
        let notification = Notification {
            posted: n,
            icon_path,
            app_icon_path,
        };
        let Some(rec) = st.devices.record_mut(&id) else {
            return;
        };
        rec.notifications.insert(key.clone(), notification.clone());

        if missing.is_empty() {
            st.pending_notifs.remove(&(id.clone(), key.clone()));
            st.devices.emit(Event::NotificationPosted {
                device_id: id,
                notification,
            });
            return;
        }
        for hash in &missing {
            if self.blobs.begin_request(hash) {
                s.send(Msg::BlobRequest(pb::BlobRequest { hash: hash.clone() }));
            }
            st.pending_icons
                .entry(hash.clone())
                .or_default()
                .insert((id.clone(), key.clone()));
        }
        st.pending_notifs.insert((id.clone(), key.clone()), missing);
        drop(st);
        let inner = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ICON_WAIT).await;
            inner.flush_pending_notification(&id, &key);
        });
    }

    /// Emit a notification that is still waiting for icons (timeout path).
    fn flush_pending_notification(&self, id: &str, key: &str) {
        let mut st = self.lock();
        let Some(hashes) = st.pending_notifs.remove(&(id.to_string(), key.to_string())) else {
            return;
        };
        for h in hashes {
            if let Some(set) = st.pending_icons.get_mut(&h) {
                set.remove(&(id.to_string(), key.to_string()));
                if set.is_empty() {
                    st.pending_icons.remove(&h);
                }
            }
        }
        if let Some(n) = st
            .devices
            .record(id)
            .and_then(|r| r.notifications.get(key))
            .cloned()
        {
            debug!("emitting notification {key} without all icons");
            st.devices.emit(Event::NotificationPosted {
                device_id: id.to_string(),
                notification: n,
            });
        }
    }

    pub(crate) fn on_notification_removed(&self, s: &Arc<SessionHandle>, n: NotificationRemoved) {
        let id = s.peer.device_id.clone();
        let mut st = self.lock();
        st.pending_notifs.remove(&(id.clone(), n.key.clone()));
        let existed = st
            .devices
            .record_mut(&id)
            .map(|r| r.notifications.remove(&n.key).is_some())
            .unwrap_or(false);
        if existed {
            st.devices.emit(Event::NotificationRemoved {
                device_id: id,
                key: n.key,
                reason: n.reason,
            });
        }
    }

    pub(crate) fn on_blob_request(&self, s: &Arc<SessionHandle>, r: pb::BlobRequest) {
        if !is_hash(&r.hash) {
            s.send(Msg::Blob(pb::Blob {
                hash: r.hash,
                mime: String::new(),
                data: Vec::new(),
                not_found: true,
            }));
            return;
        }
        if let Some(path) = self.blobs.get(&r.hash) {
            if let Ok(data) = std::fs::read(&path) {
                s.send(Msg::Blob(pb::Blob {
                    hash: r.hash,
                    mime: mime_for_path(&path).into(),
                    data,
                    not_found: false,
                }));
                return;
            }
        }
        let st = self.lock();
        st.devices.emit(Event::BlobRequested {
            device_id: s.peer.device_id.clone(),
            hash: r.hash,
        });
    }

    pub(crate) fn on_blob(&self, s: &Arc<SessionHandle>, b: pb::Blob) {
        let hash = b.hash.clone();
        if !is_hash(&hash) {
            warn!(
                "blob with malformed hash from {}",
                short_id(&s.peer.device_id)
            );
            return;
        }
        let stored = if b.not_found {
            self.blobs.finish_request(&hash);
            None
        } else {
            match self.blobs.store_with_mime(&hash, &b.data, &b.mime) {
                Ok(p) => Some(p),
                Err(e) => {
                    warn!("rejecting blob from {}: {e}", short_id(&s.peer.device_id));
                    None
                }
            }
        };
        let mut st = self.lock();
        if let Some(p) = &stored {
            st.devices.emit(Event::BlobReceived {
                hash: hash.clone(),
                path: p.clone(),
            });
        }
        let waiting = st.pending_icons.remove(&hash).unwrap_or_default();
        for (dev, key) in waiting {
            let Some(rec) = st.devices.record_mut(&dev) else {
                continue;
            };
            let Some(n) = rec.notifications.get_mut(&key) else {
                continue;
            };
            if let Some(p) = &stored {
                if n.posted.icon_hash == hash {
                    n.icon_path = Some(p.clone());
                }
                if n.posted.app_icon_hash == hash {
                    n.app_icon_path = Some(p.clone());
                }
            }
            let n = n.clone();
            let done = match st.pending_notifs.get_mut(&(dev.clone(), key.clone())) {
                Some(set) => {
                    set.remove(&hash);
                    set.is_empty()
                }
                None => false,
            };
            if done {
                st.pending_notifs.remove(&(dev.clone(), key.clone()));
                st.devices.emit(Event::NotificationPosted {
                    device_id: dev,
                    notification: n,
                });
            }
        }
    }
}
