// SPDX-License-Identifier: GPL-3.0-or-later
//! Pairing state machine (SAS flow and QR fast path) as specified in
//! docs/reference/protocol.md.

use std::sync::Arc;
use std::time::Instant;

use tether_proto::v1::envelope::Msg;
use tether_proto::v1::{PairConfirm, PairReject, PairRequest, PairResponse, Unpair};
use tracing::{info, warn};

use super::state::{PairingCtx, State};
use super::Inner;
use crate::device::{Event, PairState};
use crate::error::{Error, Result};
use crate::identity::der_to_pem;
use crate::now_ms;
use crate::pairing::{self, random_nonce, NONCE_LEN, PAIRING_TIMEOUT};
use crate::session::SessionHandle;
use crate::trust::TrustedDevice;

fn nonce_from(bytes: &[u8]) -> Option<[u8; NONCE_LEN]> {
    bytes.try_into().ok()
}

/// Reset the device's visible pairing state after an attempt ended.
fn reset_pair_state(st: &mut State, id: &str) {
    if let Some(rec) = st.devices.record_mut(id) {
        rec.device.sas = None;
        rec.device.pair_state = if rec.device.paired {
            PairState::Paired
        } else {
            PairState::None
        };
    }
    st.devices.changed(id);
}

fn fail(st: &mut State, id: &str, reason: &str) {
    st.pairings.remove(id);
    reset_pair_state(st, id);
    st.devices.emit(Event::PairingFinished {
        device_id: id.to_string(),
        success: false,
        reason: reason.to_string(),
    });
}

impl Inner {
    fn spawn_pairing_timeout(self: &Arc<Self>, id: String, started: Instant) {
        let inner = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(PAIRING_TIMEOUT).await;
            let mut st = inner.lock();
            let timed_out = st.pairings.get(&id).is_some_and(|c| c.started == started);
            if timed_out {
                warn!("pairing with {} timed out", &id[..8]);
                if let Some(s) = st.session_for(&id) {
                    s.send(Msg::PairReject(PairReject {
                        reason: "timeout".into(),
                    }));
                }
                fail(&mut st, &id, "timeout");
            }
        });
    }

    pub(crate) async fn request_pair(
        self: &Arc<Self>,
        id: &str,
        qr_secret: Option<Vec<u8>>,
    ) -> Result<()> {
        {
            let st = self.lock();
            let dev = st
                .devices
                .get(id)
                .ok_or_else(|| Error::UnknownDevice(id.into()))?;
            if dev.paired {
                return Err(Error::Pairing(
                    "device is already paired; unpair first".into(),
                ));
            }
            if st.pairings.contains_key(id) {
                return Err(Error::Pairing("pairing already in progress".into()));
            }
        }
        let session = self.connect_device(id).await?;
        let started = Instant::now();
        {
            let mut st = self.lock();
            if st.pairings.contains_key(id) {
                return Err(Error::Pairing("pairing already in progress".into()));
            }
            let our_nonce = random_nonce();
            let proof = qr_secret
                .as_deref()
                .map(|s| pairing::qr_proof(s, self.identity.device_id()).to_vec())
                .unwrap_or_default();
            st.pairings.insert(
                id.to_string(),
                PairingCtx {
                    session_id: session.id,
                    our_nonce,
                    peer_nonce: None,
                    initiated_by_us: true,
                    we_confirmed: false,
                    peer_confirmed: false,
                    sas: None,
                    via_qr: qr_secret.is_some(),
                    qr_secret,
                    started,
                },
            );
            session.send(Msg::PairRequest(PairRequest {
                nonce: our_nonce.to_vec(),
                qr_proof: proof,
            }));
            if let Some(rec) = st.devices.record_mut(id) {
                rec.device.pair_state = PairState::RequestedByUs;
                rec.device.sas = None;
            }
            st.devices.changed(id);
            info!(
                "pairing requested with {} ({})",
                session.peer.name,
                &id[..8]
            );
        }
        self.spawn_pairing_timeout(id.to_string(), started);
        Ok(())
    }

    pub(crate) fn on_pair_request(self: &Arc<Self>, s: &Arc<SessionHandle>, req: PairRequest) {
        let id = s.peer.device_id.clone();
        let Some(peer_nonce) = nonce_from(&req.nonce) else {
            warn!(
                "PairRequest from {} with bad nonce length; closing",
                &id[..8]
            );
            s.close();
            return;
        };
        let started = Instant::now();
        let mut st = self.lock();

        if let Some(existing) = st.pairings.get(&id) {
            if existing.initiated_by_us && existing.peer_nonce.is_none() {
                // Simultaneous initiation: the smaller device id's request wins.
                if self.identity.device_id() < id.as_str() {
                    info!(
                        "simultaneous PairRequest from {}; ours takes precedence",
                        &id[..8]
                    );
                    return;
                }
                info!(
                    "simultaneous PairRequest from {}; theirs takes precedence",
                    &id[..8]
                );
                st.pairings.remove(&id);
            } else {
                s.send(Msg::PairReject(PairReject {
                    reason: "busy".into(),
                }));
                return;
            }
        }

        let our_nonce = random_nonce();
        let sas = pairing::sas(self.identity.device_id(), &our_nonce, &id, &peer_nonce);
        let mut ctx = PairingCtx {
            session_id: s.id,
            our_nonce,
            peer_nonce: Some(peer_nonce),
            initiated_by_us: false,
            we_confirmed: false,
            peer_confirmed: false,
            sas: Some(sas.clone()),
            qr_secret: None,
            via_qr: false,
            started,
        };

        if !req.qr_proof.is_empty() {
            let ok = st.qr.as_mut().is_some_and(|q| q.redeem(&id, &req.qr_proof));
            if ok {
                info!("QR proof from {} ({}) accepted", s.peer.name, &id[..8]);
                st.qr = None;
                ctx.via_qr = true;
                ctx.we_confirmed = true;
                s.send(Msg::PairResponse(PairResponse {
                    nonce: our_nonce.to_vec(),
                    qr_accepted: true,
                }));
                s.send(Msg::PairConfirm(PairConfirm {}));
                st.pairings.insert(id.clone(), ctx);
                if let Some(rec) = st.devices.record_mut(&id) {
                    rec.device.pair_state = PairState::Confirming;
                    rec.device.sas = None;
                }
                st.devices.changed(&id);
                st.devices.emit(Event::QrPairingStarted {
                    device_id: id.clone(),
                });
                drop(st);
                self.spawn_pairing_timeout(id, started);
            } else {
                warn!("invalid QR proof from {} ({})", s.peer.name, &id[..8]);
                s.send(Msg::PairReject(PairReject {
                    reason: "mismatch".into(),
                }));
                st.devices.emit(Event::PairingFinished {
                    device_id: id.clone(),
                    success: false,
                    reason: "mismatch".into(),
                });
                reset_pair_state(&mut st, &id);
            }
            return;
        }

        s.send(Msg::PairResponse(PairResponse {
            nonce: our_nonce.to_vec(),
            qr_accepted: false,
        }));
        st.pairings.insert(id.clone(), ctx);
        if let Some(rec) = st.devices.record_mut(&id) {
            rec.device.pair_state = PairState::RequestedByPeer;
            rec.device.sas = Some(sas.clone());
        }
        st.devices.changed(&id);
        st.devices.emit(Event::PairingSasReady {
            device_id: id.clone(),
            sas,
            initiated_by_us: false,
        });
        info!("pairing requested by {} ({})", s.peer.name, &id[..8]);
        drop(st);
        self.spawn_pairing_timeout(id, started);
    }

    pub(crate) fn on_pair_response(&self, s: &Arc<SessionHandle>, resp: PairResponse) {
        let id = s.peer.device_id.clone();
        let mut st = self.lock();
        let Some(ctx) = st.pairings.get_mut(&id) else {
            warn!("unexpected PairResponse from {}", &id[..8]);
            return;
        };
        if !ctx.initiated_by_us || ctx.peer_nonce.is_some() {
            warn!("PairResponse from {} in wrong state; ignoring", &id[..8]);
            return;
        }
        let Some(peer_nonce) = nonce_from(&resp.nonce) else {
            warn!(
                "PairResponse from {} with bad nonce length; closing",
                &id[..8]
            );
            s.close();
            return;
        };
        ctx.peer_nonce = Some(peer_nonce);
        let sas = pairing::sas(self.identity.device_id(), &ctx.our_nonce, &id, &peer_nonce);
        ctx.sas = Some(sas.clone());
        if ctx.qr_secret.is_some() && resp.qr_accepted {
            ctx.via_qr = true;
            ctx.we_confirmed = true;
            s.send(Msg::PairConfirm(PairConfirm {}));
            let done = ctx.peer_confirmed;
            if let Some(rec) = st.devices.record_mut(&id) {
                rec.device.pair_state = PairState::Confirming;
            }
            st.devices.changed(&id);
            if done {
                self.finish_pairing(&mut st, &id);
            }
            return;
        }
        ctx.via_qr = false;
        if let Some(rec) = st.devices.record_mut(&id) {
            rec.device.pair_state = PairState::Confirming;
            rec.device.sas = Some(sas.clone());
        }
        st.devices.changed(&id);
        st.devices.emit(Event::PairingSasReady {
            device_id: id,
            sas,
            initiated_by_us: true,
        });
    }

    pub(crate) fn on_pair_confirm(&self, s: &Arc<SessionHandle>) {
        let id = s.peer.device_id.clone();
        let mut st = self.lock();
        let Some(ctx) = st.pairings.get_mut(&id) else {
            warn!("unexpected PairConfirm from {}", &id[..8]);
            return;
        };
        if ctx.peer_nonce.is_none() {
            warn!(
                "PairConfirm from {} before nonce exchange; ignoring",
                &id[..8]
            );
            return;
        }
        ctx.peer_confirmed = true;
        if ctx.we_confirmed {
            self.finish_pairing(&mut st, &id);
        }
    }

    pub(crate) fn on_pair_reject(&self, s: &Arc<SessionHandle>, reason: String) {
        let id = s.peer.device_id.clone();
        let mut st = self.lock();
        if st.pairings.contains_key(&id) {
            info!(
                "pairing rejected by {} ({}): {}",
                s.peer.name,
                &id[..8],
                reason
            );
            let reason = if reason.is_empty() {
                "user".to_string()
            } else {
                reason
            };
            fail(&mut st, &id, &reason);
        }
    }

    pub(crate) fn confirm_pair(&self, id: &str) -> Result<()> {
        let mut st = self.lock();
        let session = st.session_for(id);
        let ctx = st
            .pairings
            .get_mut(id)
            .ok_or_else(|| Error::Pairing("no pairing in progress".into()))?;
        if ctx.sas.is_none() {
            return Err(Error::Pairing("the peer has not answered yet".into()));
        }
        if ctx.we_confirmed {
            return Ok(());
        }
        let session = session.ok_or_else(|| Error::NotConnected(id.into()))?;
        ctx.we_confirmed = true;
        let done = ctx.peer_confirmed;
        session.send(Msg::PairConfirm(PairConfirm {}));
        if let Some(rec) = st.devices.record_mut(id) {
            rec.device.pair_state = PairState::Confirming;
        }
        st.devices.changed(id);
        if done {
            self.finish_pairing(&mut st, id);
        }
        Ok(())
    }

    pub(crate) fn reject_pair(&self, id: &str) -> Result<()> {
        let mut st = self.lock();
        if !st.pairings.contains_key(id) {
            return Err(Error::Pairing("no pairing in progress".into()));
        }
        if let Some(s) = st.session_for(id) {
            s.send(Msg::PairReject(PairReject {
                reason: "user".into(),
            }));
        }
        fail(&mut st, id, "user");
        Ok(())
    }

    pub(crate) fn unpair(&self, id: &str) -> Result<()> {
        let mut st = self.lock();
        if st.devices.get(id).is_none() {
            return Err(Error::UnknownDevice(id.into()));
        }
        if let Ok(mut trust) = self.trust.lock() {
            if let Err(e) = trust.remove(id) {
                warn!("failed to update trust store: {e}");
            }
        }
        if let Some(s) = st.session_for(id) {
            s.send(Msg::Unpair(Unpair {}));
            s.set_paired(false);
            s.close_after_flush();
        } else {
            st.pending_unpair.insert(id.to_string());
        }
        st.pairings.remove(id);
        if let Some(rec) = st.devices.record_mut(id) {
            rec.device.paired = false;
            rec.device.pair_state = PairState::None;
            rec.device.sas = None;
            rec.next_dial = None;
            rec.release_hold();
        }
        st.devices.changed(id);
        info!("unpaired {}", &id[..8]);
        Ok(())
    }

    pub(crate) fn on_unpair_received(&self, s: &Arc<SessionHandle>) {
        let id = s.peer.device_id.clone();
        let mut st = self.lock();
        info!("{} ({}) unpaired from us", s.peer.name, &id[..8]);
        if let Ok(mut trust) = self.trust.lock() {
            if let Err(e) = trust.remove(&id) {
                warn!("failed to update trust store: {e}");
            }
        }
        // Only tear the session down if it was carrying paired traffic; an already
        // unpaired session is kept so the user can re-pair over it.
        let was_paired = s.is_paired();
        s.set_paired(false);
        if was_paired {
            s.close();
        }
        st.pairings.remove(&id);
        if let Some(rec) = st.devices.record_mut(&id) {
            rec.device.paired = false;
            rec.device.pair_state = PairState::None;
            rec.device.sas = None;
            rec.next_dial = None;
            rec.release_hold();
        }
        st.devices.changed(&id);
    }

    /// Both sides confirmed: persist the trusted record and mark the session paired.
    fn finish_pairing(&self, st: &mut State, id: &str) {
        let Some(ctx) = st.pairings.remove(id) else {
            return;
        };
        let Some(session) = st.sessions.get(&ctx.session_id).cloned() else {
            fail(st, id, "disconnected");
            return;
        };
        let (name, kind) = st
            .devices
            .get(id)
            .map(|d| (d.name.clone(), d.kind))
            .unwrap_or((session.peer.name.clone(), session.peer.kind));
        let record = TrustedDevice {
            id: id.to_string(),
            name,
            kind: kind.to_string(),
            cert_pem: der_to_pem(&session.peer_cert_der),
            paired_at: now_ms(),
        };
        match self.trust.lock() {
            Ok(mut trust) => {
                if let Err(e) = trust.insert(record) {
                    warn!("failed to persist trusted device: {e}");
                }
            }
            Err(_) => warn!("trust store lock poisoned"),
        }
        session.set_paired(true);
        if let Some(rec) = st.devices.record_mut(id) {
            rec.device.paired = true;
            rec.device.pair_state = PairState::Paired;
            rec.device.sas = None;
            rec.release_hold();
        }
        st.devices.changed(id);
        st.devices.emit(Event::PairingFinished {
            device_id: id.to_string(),
            success: true,
            reason: String::new(),
        });
        info!(
            "paired with {} ({}){}",
            session.peer.name,
            &id[..8],
            if ctx.via_qr { " via QR" } else { "" }
        );
    }
}
