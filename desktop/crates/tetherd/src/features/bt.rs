// SPDX-License-Identifier: GPL-3.0-or-later
//! Bluetooth glue between BlueZ ([`crate::bluetooth`]) and Tether devices:
//! `BtState`/`BtAddress` per device, `BtIdentity` exchange (on connect and
//! whenever a field changes), the guided `PairBluetooth` flow and
//! `ConnectBluetooth`/`DisconnectBluetooth`.

use std::sync::Arc;

use tether_i18n::gettext;
use tether_proto::v1::{self as pb};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use super::{device_props_changed, device_signal, lock, DeviceState, Features};
use crate::bluetooth::{self, BtDevice, BtEvent, PairTarget, PeerBt};
use crate::dbus::short_id;

impl Features {
    /// Names the phone may carry over Bluetooth.
    fn bt_names(&self, dev: &DeviceState) -> Vec<String> {
        let mut names = Vec::new();
        if let Some(p) = &lock(&dev.calls).peer_bt {
            if !p.name.trim().is_empty() {
                names.push(p.name.clone());
            }
        }
        if let Some(d) = self.ctx.core.device(&dev.id) {
            if !d.name.trim().is_empty() && !names.contains(&d.name) {
                names.push(d.name);
            }
        }
        names
    }

    /// The phone among BlueZ devices.
    fn bt_match(&self, dev: &DeviceState) -> Option<BtDevice> {
        let snap = self.ctx.bt.snapshot();
        let known = self.ctx.config.get().device(&dev.id).bt_address;
        let bonded = lock(&dev.calls)
            .peer_bt
            .as_ref()
            .is_some_and(|p| p.bonded_to_peer);
        bluetooth::match_phone(&snap, &known, &self.bt_names(dev), bonded).cloned()
    }

    /// `BtState`.
    pub fn bt_state(&self, dev: &DeviceState) -> &'static str {
        let snap = self.ctx.bt.snapshot();
        let phone = self.bt_match(dev);
        let peer = lock(&dev.calls).peer_bt.clone();
        bluetooth::bt_state(&snap, phone.as_ref(), peer.as_ref())
    }

    /// `BtAddress`.
    pub fn bt_address(&self, dev: &DeviceState) -> String {
        self.bt_match(dev).map(|d| d.address).unwrap_or_default()
    }

    /// Recompute state/address of one device, emit changes, send our
    /// `BtIdentity` when it changed (`force` on a new session).
    pub async fn bt_refresh_device(&self, dev: &Arc<DeviceState>, force: bool) {
        let snap = self.ctx.bt.snapshot();
        let phone = self.bt_match(dev);
        let (state, address) = {
            let peer = lock(&dev.calls).peer_bt.clone();
            (
                bluetooth::bt_state(&snap, phone.as_ref(), peer.as_ref()),
                phone
                    .as_ref()
                    .map(|d| d.address.clone())
                    .unwrap_or_default(),
            )
        };
        let (state_changed, addr_changed) = {
            let mut st = lock(&dev.calls);
            let s = st.bt_state != state;
            let a = st.bt_address != address;
            st.bt_state = state;
            st.bt_address = address.clone();
            (s, a)
        };
        if state_changed {
            debug!("BtState of {} = {state}", &dev.id[..8]);
            device_props_changed!(self, &dev.id, bt_state_changed);
        }
        if addr_changed {
            device_props_changed!(self, &dev.id, bt_address_changed);
        }
        // Remember a bonded phone's address (the phone cannot tell us later).
        if let Some(p) = phone.as_ref().filter(|p| p.paired) {
            let cur = self.ctx.config.get().device(&dev.id).bt_address;
            if cur != p.address {
                let (id, addr) = (dev.id.clone(), p.address.clone());
                self.ctx.config.update(|c| {
                    c.devices.entry(id).or_default().bt_address = addr;
                });
            }
        }
        if self.ctx.core.feature_active(&dev.id, "bluetooth") {
            let ours = bluetooth::desktop_identity(&snap, phone.as_ref());
            let send = {
                let st = lock(&dev.calls);
                force || st.bt_sent.as_ref() != Some(&ours)
            };
            if send {
                match self.ctx.core.send_bt_identity(&dev.id, ours.clone()) {
                    Ok(()) => {
                        debug!("BtIdentity to {}: {ours:?}", &dev.id[..8]);
                        lock(&dev.calls).bt_sent = Some(ours);
                    }
                    Err(e) => debug!("BtIdentity to {}: {e}", &dev.id[..8]),
                }
            }
        }
        if state_changed {
            // A dropped HFP link ends PC routing; a new one may enable it.
            let features = self.clone_arc();
            let dev = dev.clone();
            tokio::spawn(async move { features.audio_update(&dev).await });
        }
    }

    /// `BtIdentity` from the phone.
    pub async fn on_bt_identity(&self, dev: &Arc<DeviceState>, id: &pb::BtIdentity) {
        debug!("BtIdentity from {}: {id:?}", &dev.id[..8]);
        lock(&dev.calls).peer_bt = Some(PeerBt {
            name: id.name.clone(),
            enabled: id.enabled,
            bonded_to_peer: id.bonded_to_peer,
            hfp_connected: id.hfp_connected,
        });
        self.bt_refresh_device(dev, false).await;
    }

    /// Follow BlueZ changes and pairing progress.
    pub fn spawn_bt_events(self: &Arc<Self>, mut rx: mpsc::UnboundedReceiver<BtEvent>) {
        let me = self.clone();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    BtEvent::Changed => {
                        let devices: Vec<Arc<DeviceState>> =
                            lock(&me.devices).values().cloned().collect();
                        for dev in devices {
                            me.bt_refresh_device(&dev, false).await;
                        }
                    }
                    BtEvent::Pairing {
                        device_id,
                        stage,
                        detail,
                    } => {
                        device_signal!(
                            me,
                            &device_id,
                            bluetooth_pairing(stage.to_string(), detail)
                        );
                    }
                    BtEvent::Paired { device_id, address } => {
                        info!("Bluetooth paired with {} ({address})", short_id(&device_id));
                        let id = device_id.clone();
                        me.ctx.config.update(|c| {
                            c.devices.entry(id).or_default().bt_address = address;
                        });
                        if let Ok(dev) = me.device(&device_id) {
                            me.bt_refresh_device(&dev, false).await;
                        }
                    }
                }
            }
        });
    }

    /// `PairBluetooth()`: runs in the background; progress via `BluetoothPairing`.
    pub fn pair_bluetooth(&self, dev: &Arc<DeviceState>) -> anyhow::Result<()> {
        if !self.ctx.bt.bluez_present() {
            anyhow::bail!(gettext(
                "Bluetooth is not available on this computer (BlueZ not running)"
            ));
        }
        let names = self.bt_names(dev);
        if names.is_empty() {
            anyhow::bail!("the phone's name is unknown; connect it over Tetheron first");
        }
        let target = PairTarget {
            device_id: dev.id.clone(),
            names,
            known_address: self.ctx.config.get().device(&dev.id).bt_address,
        };
        let core = self.ctx.core.clone();
        let (c1, c2) = (core.clone(), core);
        let (id1, id2) = (dev.id.clone(), dev.id.clone());
        let bt = self.ctx.bt.clone();
        tokio::spawn(async move {
            bt.pair(
                target,
                move || {
                    if let Err(e) = c1.bt_request(&id1, pb::bt_request::Kind::Pair) {
                        debug!("BtRequest PAIR: {e}");
                    }
                },
                move || {
                    if let Err(e) = c2.bt_request(&id2, pb::bt_request::Kind::Connect) {
                        debug!("BtRequest CONNECT: {e}");
                    }
                },
            )
            .await;
        });
        Ok(())
    }

    /// `ConnectBluetooth()`.
    pub async fn connect_bluetooth(&self, dev: &Arc<DeviceState>) -> anyhow::Result<()> {
        let state = self.bt_state(dev);
        let phone = self.bt_match(dev).filter(|p| p.paired).ok_or_else(|| {
            anyhow::anyhow!(
                "the phone is not paired over Bluetooth (BtState = {state}); use PairBluetooth"
            )
        })?;
        if state == "off" {
            anyhow::bail!("the Bluetooth adapter is off");
        }
        if let Err(e) = self
            .ctx
            .core
            .bt_request(&dev.id, pb::bt_request::Kind::Connect)
        {
            debug!("BtRequest CONNECT: {e}");
        }
        let r = self.ctx.bt.connect_device(&phone.path).await;
        self.ctx.bt.refresh().await;
        if let Err(e) = &r {
            warn!("ConnectBluetooth {}: {e:#}", &dev.id[..8]);
        }
        r
    }

    /// `DisconnectBluetooth()`.
    pub async fn disconnect_bluetooth(&self, dev: &Arc<DeviceState>) -> anyhow::Result<()> {
        let phone = self
            .bt_match(dev)
            .filter(|p| p.connected)
            .ok_or_else(|| anyhow::anyhow!("the phone is not connected over Bluetooth"))?;
        let r = self.ctx.bt.disconnect_device(&phone.path).await;
        self.ctx.bt.refresh().await;
        r
    }
}
