// SPDX-License-Identifier: GPL-3.0-or-later
//! DND, find-my-phone, connectivity, clipboard and share handling.

use std::sync::Arc;
use std::time::Duration;

use tether_proto::v1::{self as pb};
use tracing::{debug, info};

use super::{device_props_changed, device_signal, lock, DeviceState, Features};

/// `RingPhone` auto-stops on the phone after this long; mirror it locally.
const RING_TIMEOUT: Duration = Duration::from_secs(60);

/// Latest status of one device.
#[derive(Default)]
pub struct MiscState {
    /// Last `DndState`.
    pub dnd: Option<pb::DndState>,
    /// Last `Connectivity`.
    pub connectivity: Option<pb::Connectivity>,
    /// Find-my-phone in progress.
    pub ringing: bool,
    ring_seq: u64,
    /// Last text received from the phone.
    pub last_clipboard: String,
}

/// `DndFilter` as the D-Bus string.
pub fn dnd_filter_str(v: i32) -> &'static str {
    match pb::DndFilter::try_from(v) {
        Ok(pb::DndFilter::All) => "all",
        Ok(pb::DndFilter::Priority) => "priority",
        Ok(pb::DndFilter::Alarms) => "alarms",
        Ok(pb::DndFilter::None) => "none",
        _ => "unknown",
    }
}

/// Parse the D-Bus DND filter name.
pub fn dnd_filter_from_str(s: &str) -> Option<pb::DndFilter> {
    Some(match s {
        "all" | "off" => pb::DndFilter::All,
        "priority" => pb::DndFilter::Priority,
        "alarms" => pb::DndFilter::Alarms,
        "none" | "total" => pb::DndFilter::None,
        _ => return None,
    })
}

/// `(sub_id, carrier, network_type, level, data_active)` tuples for the `Sims` property.
pub fn sim_tuples(c: &Option<pb::Connectivity>) -> Vec<(i32, String, String, u32, bool)> {
    c.as_ref()
        .map(|c| {
            c.sims
                .iter()
                .map(|s| {
                    let carrier = if s.carrier.is_empty() {
                        s.display_name.clone()
                    } else {
                        s.carrier.clone()
                    };
                    (
                        s.sub_id,
                        carrier,
                        s.network_type.clone(),
                        s.level.min(4),
                        s.data_active,
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

impl Features {
    /// `DndState` push.
    pub async fn on_dnd_state(&self, dev: &Arc<DeviceState>, s: &pb::DndState) {
        lock(&dev.misc).dnd = Some(*s);
        device_props_changed!(self, &dev.id, dnd_filter_changed, dnd_can_change_changed);
    }

    /// `Connectivity` push.
    pub async fn on_connectivity(&self, dev: &Arc<DeviceState>, c: &pb::Connectivity) {
        lock(&dev.misc).connectivity = Some(c.clone());
        device_props_changed!(
            self,
            &dev.id,
            sims_changed,
            wifi_ssid_changed,
            wifi_level_changed,
            airplane_mode_changed
        );
    }

    async fn store_clipboard(&self, dev: &Arc<DeviceState>, text: &str) {
        lock(&dev.misc).last_clipboard = text.to_string();
        device_signal!(self, &dev.id, clipboard_received(text.to_string()));
        device_props_changed!(self, &dev.id, last_clipboard_changed);
    }

    /// `Clipboard` from the phone (honours `ClipboardSync`).
    pub async fn on_clipboard(&self, dev: &Arc<DeviceState>, c: &pb::Clipboard) {
        if !self.ctx.config.get().clipboard_from_phone() {
            debug!("clipboard from {} ignored (ClipboardSync)", &dev.id[..8]);
            return;
        }
        info!("clipboard from {} ({} bytes)", &dev.id[..8], c.text.len());
        self.store_clipboard(dev, &c.text).await;
    }

    /// `ShareText` from the phone's share sheet.
    pub async fn on_share(&self, dev: &Arc<DeviceState>, s: &pb::ShareText) {
        info!(
            "share from {}: open={} url={:?} text={} chars",
            &dev.id[..8],
            s.open,
            s.url,
            s.text.chars().count()
        );
        device_signal!(
            self,
            &dev.id,
            share_received(s.text.clone(), s.url.clone(), s.open)
        );
        if !s.open {
            let text = if s.text.is_empty() { &s.url } else { &s.text };
            if !text.is_empty() {
                self.store_clipboard(dev, text).await;
                if let Some(m) = &self.ctx.mirror {
                    let name = self
                        .ctx
                        .core
                        .device(&dev.id)
                        .map(|d| d.name)
                        .unwrap_or_else(|| "phone".into());
                    m.simple(
                        "edit-paste",
                        &format!("Shared from {name}"),
                        &text.chars().take(300).collect::<String>(),
                    )
                    .await;
                }
            }
        }
    }

    /// `SetDnd`.
    pub fn set_dnd(&self, dev: &DeviceState, filter: &str) -> anyhow::Result<()> {
        let f = dnd_filter_from_str(filter)
            .ok_or_else(|| anyhow::anyhow!("unknown DND filter {filter:?}"))?;
        if lock(&dev.misc).dnd.as_ref().is_some_and(|d| !d.can_change) {
            anyhow::bail!("the phone has not granted notification-policy access");
        }
        self.ctx.core.set_dnd(&dev.id, f)?;
        Ok(())
    }

    /// `RingPhone{start}` with the local `Ringing` flag.
    pub async fn ring_phone(&self, dev: &Arc<DeviceState>, start: bool) -> anyhow::Result<()> {
        self.ctx.core.ring_phone(&dev.id, start)?;
        let seq = {
            let mut st = lock(&dev.misc);
            st.ringing = start;
            st.ring_seq += 1;
            st.ring_seq
        };
        device_props_changed!(self, &dev.id, ringing_changed);
        if start {
            let features = self.clone_arc();
            let dev = dev.clone();
            tokio::spawn(async move {
                tokio::time::sleep(RING_TIMEOUT).await;
                let stop = {
                    let mut st = lock(&dev.misc);
                    if st.ring_seq == seq && st.ringing {
                        st.ringing = false;
                        true
                    } else {
                        false
                    }
                };
                if stop {
                    device_props_changed!(features, &dev.id, ringing_changed);
                }
            });
        }
        Ok(())
    }

    /// `Clipboard` to the phone (honours `ClipboardSync`).
    pub fn send_clipboard(&self, dev: &DeviceState, text: &str) -> anyhow::Result<()> {
        if !self.ctx.config.get().clipboard_to_phone() {
            anyhow::bail!("ClipboardSync does not allow desktop → phone");
        }
        self.ctx.core.send_clipboard(&dev.id, text)?;
        Ok(())
    }

    /// Clear volatile status on disconnect.
    pub async fn misc_on_disconnected(&self, dev: &Arc<DeviceState>) {
        let ringing = {
            let mut st = lock(&dev.misc);
            let r = st.ringing;
            st.ringing = false;
            st.ring_seq += 1;
            st.connectivity = None;
            st.dnd = None;
            r
        };
        if ringing {
            device_props_changed!(self, &dev.id, ringing_changed);
        }
        device_props_changed!(
            self,
            &dev.id,
            dnd_filter_changed,
            dnd_can_change_changed,
            sims_changed,
            wifi_ssid_changed,
            wifi_level_changed,
            airplane_mode_changed
        );
    }
}
