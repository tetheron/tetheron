// SPDX-License-Identifier: GPL-3.0-or-later
//! DND, find-my-phone, connectivity, clipboard and share handling.

use std::sync::Arc;
use std::time::Duration;

use tether_i18n::{gettext, gettext_f};
use tether_proto::v1::{self as pb};
use tracing::{debug, info};

use super::{device_props_changed, device_signal, lock, DeviceState, Features};
use crate::dbus::short_id;

/// Bus name of the GTK app (GApplication id).
const GTK_APP_ID: &str = "org.tether.Tether";

/// Sets the desktop clipboard with `wl-copy` (Wayland) or `xclip` (X11) when installed.
async fn set_clipboard_with_tool(text: &str) {
    use tokio::io::AsyncWriteExt;
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let (prog, args): (&str, &[&str]) = if wayland {
        ("wl-copy", &[])
    } else {
        ("xclip", &["-selection", "clipboard"])
    };
    let child = tokio::process::Command::new(prog)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match child {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes()).await;
            }
            // xclip/wl-copy fork to keep serving the selection; reap the parent.
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            debug!("desktop clipboard set with {prog}");
        }
        Err(e) => debug!("cannot set clipboard without the GTK app ({prog}: {e})"),
    }
}

/// Current X11 CLIPBOARD text via `xclip`, `None` if unavailable or not text.
async fn read_clipboard_x11() -> Option<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::process::Command::new("xclip")
            .args(["-selection", "clipboard", "-o", "-t", "UTF8_STRING"])
            .stderr(std::process::Stdio::null())
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() || out.stdout.len() > 1024 * 1024 {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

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

/// A remembered SIM as the default for a new message or call: itself while
/// the phone still has it (or has not told its SIMs yet), else -1, the
/// phone's own default.
pub fn usable_sim(remembered: Option<i32>, connectivity: &Option<pb::Connectivity>) -> i32 {
    let Some(sub_id) = remembered.filter(|s| *s >= 0) else {
        return -1;
    };
    match connectivity {
        Some(c) if !c.sims.is_empty() && !c.sims.iter().any(|s| s.sub_id == sub_id) => -1,
        _ => sub_id,
    }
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
        self.dnd_sync_phone_reported(dev, s).await;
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
        // The GTK app owns the desktop clipboard (ADR-0013). When it is not running, set
        // the clipboard ourselves so phone -> desktop sync still works.
        if !self.gtk_app_running().await {
            set_clipboard_with_tool(&c.text).await;
        }
    }

    /// X11 fallback for desktop -> phone sync while the GTK app is not running: poll the
    /// CLIPBOARD selection with `xclip` once a second and send changes to connected phones.
    /// The GTK app does this itself when it runs (ADR-0013); Wayland has no daemon-side way.
    pub fn spawn_clipboard_poller(self: &Arc<Self>) {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_none() {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let mut last: Option<String> = None;
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tick.tick().await;
                if !me.ctx.config.get().clipboard_to_phone() || me.gtk_app_running().await {
                    last = None;
                    continue;
                }
                let targets: Vec<String> = me
                    .ctx
                    .core
                    .devices()
                    .into_iter()
                    .filter(|d| d.connected && d.capabilities.iter().any(|c| c == "clipboard"))
                    .map(|d| d.id)
                    .collect();
                if targets.is_empty() {
                    continue;
                }
                let Some(text) = read_clipboard_x11().await else {
                    continue;
                };
                let first = last.is_none();
                if last.as_deref() == Some(text.as_str()) {
                    continue;
                }
                last = Some(text.clone());
                if first || text.trim().is_empty() {
                    continue;
                }
                for id in targets {
                    let echo = me
                        .device(&id)
                        .map(|d| lock(&d.misc).last_clipboard == text)
                        .unwrap_or(false);
                    if echo {
                        continue;
                    }
                    if let Some(d) = me.device_if_open(&id) {
                        lock(&d.enhance).last_to_phone = text.clone();
                    }
                    match me.ctx.core.send_clipboard(&id, &text) {
                        Ok(()) => info!(
                            "clipboard to {} ({} bytes, daemon poller)",
                            short_id(&id),
                            text.len()
                        ),
                        Err(e) => debug!("clipboard to {}: {e}", short_id(&id)),
                    }
                }
            }
        });
    }

    async fn gtk_app_running(&self) -> bool {
        let Ok(proxy) = zbus::fdo::DBusProxy::new(&self.ctx.conn).await else {
            return false;
        };
        let Ok(name) = zbus::names::BusName::try_from(GTK_APP_ID) else {
            return false;
        };
        proxy.name_has_owner(name).await.unwrap_or(false)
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
                        // Translators: stands in for the name of a phone when it is not known, as in "Shared from phone".
                        .unwrap_or_else(|| gettext("phone"));
                    // Translators: {device} is the name of a phone; title of a notification.
                    let summary = gettext_f("Shared from {device}", &[("device", &name)]);
                    m.simple(
                        "edit-paste",
                        &summary,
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
        // The shell helper reports the phone's clipboard; this is our own text.
        lock(&dev.enhance).last_to_phone = text.to_string();
        self.ctx.core.send_clipboard(&dev.id, text)?;
        Ok(())
    }

    /// Clear volatile status on disconnect.
    pub async fn misc_on_disconnected(&self, dev: &Arc<DeviceState>) {
        self.dnd_sync_forget(&dev.id);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembered_sim_is_used_while_the_phone_has_it() {
        let sims = |ids: &[i32]| {
            Some(pb::Connectivity {
                sims: ids
                    .iter()
                    .map(|i| pb::SimInfo {
                        sub_id: *i,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            })
        };
        assert_eq!(usable_sim(Some(2), &sims(&[1, 2])), 2);
        // The SIM was taken out: the phone's default.
        assert_eq!(usable_sim(Some(2), &sims(&[1, 3])), -1);
        // SIMs unknown (no connectivity yet, or no permission): trust it.
        assert_eq!(usable_sim(Some(2), &None), 2);
        assert_eq!(usable_sim(Some(2), &sims(&[])), 2);
        assert_eq!(usable_sim(None, &sims(&[1])), -1);
        assert_eq!(usable_sim(Some(-1), &sims(&[1])), -1);
    }
}
