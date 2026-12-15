// SPDX-License-Identifier: GPL-3.0-or-later
//! The phone's launchable apps (Milestone 4.2, capability `apps`): the list
//! comes from the normal app, is cached in the per-device database and its
//! icons are fetched through the blob cache, a few at a time.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tether_proto::v1::{self as pb};
use tracing::{debug, info, warn};

use super::{device_signal, lock, DeviceState, Features};
use crate::dbus::dicts::{put, Dict};
use crate::dbus::short_id;

/// Icon requests in flight at once.
const ICON_BATCH: usize = 8;
/// An unanswered icon request is given up after this long.
const ICON_TIMEOUT: Duration = Duration::from_secs(20);

/// Icon fetching bookkeeping of one device.
#[derive(Default)]
pub struct AppsState {
    /// Icon hashes of the current list.
    wanted: HashSet<String>,
    /// Hashes still to request.
    queue: VecDeque<String>,
    /// Requested and not yet received.
    in_flight: HashMap<String, Instant>,
    /// Icons that arrived since the last `AppsChanged`.
    unannounced: usize,
    /// A watchdog task is running.
    watching: bool,
}

/// The `GetApps()` dict of one app.
pub fn app_dict(app: &pb::AppInfo, icon_path: &str) -> Dict {
    let mut d = Dict::new();
    put(&mut d, "package", app.package.clone());
    put(&mut d, "label", app.label.clone());
    put(&mut d, "icon", icon_path.to_string());
    put(&mut d, "system", app.system);
    d
}

impl Features {
    /// Ask a phone that announces `apps` for its list.
    pub fn apps_request(&self, dev: &DeviceState) {
        if !self.ctx.core.feature_active(&dev.id, "apps") {
            return;
        }
        match self.ctx.core.request_app_list(&dev.id) {
            Ok(()) => debug!("AppListRequest to {}", &dev.id[..8]),
            Err(e) => debug!("AppListRequest to {}: {e}", &dev.id[..8]),
        }
    }

    /// `AppList` from the phone: cache it and start fetching missing icons.
    pub async fn on_app_list(self: &Arc<Self>, dev: &Arc<DeviceState>, list: &pb::AppList) {
        if let Err(e) = dev.db().replace_apps(&list.apps) {
            warn!("cannot cache the app list of {}: {e:#}", &dev.id[..8]);
        }
        let hashes: Vec<String> = list
            .apps
            .iter()
            .map(|a| a.icon_hash.clone())
            .filter(|h| !h.is_empty())
            .collect();
        let missing: VecDeque<String> = {
            let mut seen = HashSet::new();
            hashes
                .iter()
                .filter(|h| seen.insert((*h).clone()))
                .filter(|h| self.ctx.core.blob_path(h).is_none())
                .cloned()
                .collect()
        };
        info!(
            "{} apps from {} ({} icons to fetch)",
            list.apps.len(),
            &dev.id[..8],
            missing.len()
        );
        let watch = {
            let mut st = lock(&dev.apps);
            st.wanted = hashes.into_iter().collect();
            st.in_flight.retain(|h, _| missing.contains(h));
            st.queue = missing
                .into_iter()
                .filter(|h| !st.in_flight.contains_key(h))
                .collect();
            st.unannounced = 0;
            let pending = !st.queue.is_empty() || !st.in_flight.is_empty();
            let start = pending && !st.watching;
            st.watching |= start;
            start
        };
        self.apps_pump_icons(dev);
        device_signal!(self, &dev.id, apps_changed());
        if watch {
            // Requests the phone never answers must not stall the rest.
            let me = self.clone();
            let dev = dev.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    let done = {
                        let mut st = lock(&dev.apps);
                        st.in_flight.retain(|_, at| at.elapsed() < ICON_TIMEOUT);
                        let done = st.queue.is_empty() && st.in_flight.is_empty();
                        if done {
                            st.watching = false;
                        }
                        done
                    };
                    if done {
                        break;
                    }
                    me.apps_pump_icons(&dev);
                }
                me.apps_announce_icons(&dev, true).await;
            });
        }
    }

    /// `AppListChanged`: ask again.
    pub fn on_app_list_changed(&self, dev: &DeviceState) {
        self.apps_request(dev);
    }

    /// Request icons until [`ICON_BATCH`] are in flight.
    fn apps_pump_icons(&self, dev: &DeviceState) {
        loop {
            let next = {
                let mut st = lock(&dev.apps);
                if st.in_flight.len() >= ICON_BATCH {
                    return;
                }
                match st.queue.pop_front() {
                    Some(h) => h,
                    None => return,
                }
            };
            match self.ctx.core.request_blob(&dev.id, &next) {
                // Arrived in the meantime (another device, another feature).
                Ok(Some(_)) => lock(&dev.apps).unannounced += 1,
                Ok(None) => {
                    lock(&dev.apps).in_flight.insert(next, Instant::now());
                }
                Err(e) => {
                    // Not connected or no `blobs`: keep the rest for the next list.
                    debug!("app icon {}: {e}", short_id(&next));
                    lock(&dev.apps).queue.clear();
                    return;
                }
            }
        }
    }

    /// `AppsChanged` once a batch of icons is in (or all of them).
    async fn apps_announce_icons(&self, dev: &Arc<DeviceState>, force: bool) {
        let announce = {
            let mut st = lock(&dev.apps);
            let all_in = st.queue.is_empty() && st.in_flight.is_empty();
            let due = st.unannounced > 0 && (force || all_in || st.unannounced >= 2 * ICON_BATCH);
            if due {
                st.unannounced = 0;
            }
            due
        };
        if announce {
            device_signal!(self, &dev.id, apps_changed());
        }
    }

    /// A blob arrived: an app icon, perhaps.
    pub async fn apps_on_blob_received(&self, hash: &str) {
        let devices: Vec<Arc<DeviceState>> = lock(&self.devices).values().cloned().collect();
        for dev in devices {
            let ours = {
                let mut st = lock(&dev.apps);
                let ours = st.in_flight.remove(hash).is_some() || st.wanted.contains(hash);
                if ours {
                    st.queue.retain(|h| h != hash);
                    st.unannounced += 1;
                }
                ours
            };
            if ours {
                self.apps_pump_icons(&dev);
                self.apps_announce_icons(&dev, false).await;
            }
        }
    }

    /// The session ended: nothing more will arrive.
    pub fn apps_on_disconnected(&self, dev: &DeviceState) {
        let mut st = lock(&dev.apps);
        st.queue.clear();
        st.in_flight.clear();
    }

    /// `GetApps()`: the cached list with the icons that are on disk.
    pub fn app_dicts(&self, dev: &DeviceState) -> Vec<Dict> {
        let apps = match dev.db().apps() {
            Ok(a) => a,
            Err(e) => {
                warn!("cannot read the app list of {}: {e:#}", &dev.id[..8]);
                Vec::new()
            }
        };
        apps.iter()
            .map(|a| {
                let icon = if a.icon_hash.is_empty() {
                    String::new()
                } else {
                    self.ctx
                        .core
                        .blob_path(&a.icon_hash)
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default()
                };
                app_dict(a, &icon)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_dict_shape() {
        let d = app_dict(
            &pb::AppInfo {
                package: "org.example.notes".into(),
                label: "Notes".into(),
                icon_hash: "ab".repeat(32),
                system: true,
                updated_ms: 1,
            },
            "/cache/blobs/abab.png",
        );
        assert_eq!(d.len(), 4);
        assert_eq!(
            <&str>::try_from(&d["package"]).unwrap(),
            "org.example.notes"
        );
        assert_eq!(<&str>::try_from(&d["label"]).unwrap(), "Notes");
        assert_eq!(
            <&str>::try_from(&d["icon"]).unwrap(),
            "/cache/blobs/abab.png"
        );
        assert!(bool::try_from(&d["system"]).unwrap());
    }
}
