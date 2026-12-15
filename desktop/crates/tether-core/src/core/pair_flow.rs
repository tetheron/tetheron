// SPDX-License-Identifier: GPL-3.0-or-later
//! Pairing state machine as specified in docs/reference/protocol.md
//! ("Pairing", "Limits before pairing", "QR fast path") and ADR-0020.
//!
//! Code pairing commits before it reveals:
//!
//! ```text
//! initiator                          responder
//!   PairRequest{commitment}   ->       stores it, shows nothing
//!                             <-       PairResponse{nonce_r}
//!   PairReveal{nonce_i}       ->       checks the commitment
//!   shows the SAS                      shows the SAS
//!   PairConfirm               <->      PairConfirm
//! ```
//!
//! QR pairing keeps the frames it always had (`PairRequest{nonce, qr_proof}`,
//! no commitment, no reveal, no SAS).

use std::sync::Arc;
use std::time::{Duration, Instant};

use tether_proto::v1::envelope::Msg;
use tether_proto::v1::{PairConfirm, PairReject, PairRequest, PairResponse, PairReveal, Unpair};
use tracing::{debug, info, warn};

use super::state::{PairingCtx, State};
use super::Inner;
use crate::device::{Event, PairState};
use crate::error::{Error, Result};
use crate::identity::der_to_pem;
use crate::limits::{canonical_ip, REVEAL_TIMEOUT};
use crate::now_ms;
use crate::pairing::short_id;
use crate::pairing::{
    self, random_nonce, CAP_PAIR_COMMIT, COMMITMENT_LEN, NONCE_LEN, PAIRING_TIMEOUT, REASON_BUSY,
    REASON_DISCONNECTED, REASON_MISMATCH, REASON_RATE, REASON_TIMEOUT, REASON_UPGRADE, REASON_USER,
};
use crate::session::SessionHandle;
use crate::trust::TrustedDevice;

fn nonce_from(bytes: &[u8]) -> Option<[u8; NONCE_LEN]> {
    bytes.try_into().ok()
}

fn reject(s: &SessionHandle, reason: &str) {
    s.send(Msg::PairReject(PairReject {
        reason: reason.into(),
    }));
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

/// End the attempt with `id` without success and tell the listeners.
///
/// An attempt the peer started with a code counts as a rejected request
/// whatever ended it (our user, a timeout, a commitment mismatch, or the peer
/// giving up or disconnecting after we answered): the peer waits before its
/// next request is looked at. Attempts we started, and attempts that came
/// with a valid QR proof, never count.
pub(super) fn fail(st: &mut State, id: &str, reason: &str) {
    if let Some(ctx) = st.pairings.remove(id) {
        if !ctx.initiated_by_us && !ctx.via_qr {
            st.pair_limiter.rejected(ctx.remote_ip, id, Instant::now());
        }
    }
    reset_pair_state(st, id);
    st.devices.emit(Event::PairingFinished {
        device_id: id.to_string(),
        success: false,
        reason: reason.to_string(),
    });
}

impl Inner {
    /// End the attempt that began at `started` if it is still running after
    /// `after`; with `unrevealed_only`, only if the peer has not revealed its
    /// nonce by then.
    fn spawn_pairing_timeout(
        self: &Arc<Self>,
        id: String,
        started: Instant,
        after: Duration,
        unrevealed_only: bool,
    ) {
        let inner = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = inner.cancel.cancelled() => return,
                _ = tokio::time::sleep(after) => {}
            }
            let mut st = inner.lock();
            let timed_out = st.pairings.get(&id).is_some_and(|c| {
                c.started == started && (!unrevealed_only || c.peer_nonce.is_none())
            });
            if timed_out {
                warn!("pairing with {} timed out", short_id(&id));
                if let Some(s) = st.session_for(&id) {
                    reject(&s, REASON_TIMEOUT);
                }
                fail(&mut st, &id, REASON_TIMEOUT);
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
            let via_qr = qr_secret.is_some();
            if !via_qr && !session.has_capability(CAP_PAIR_COMMIT) {
                // A peer from before ADR-0020 would run the exchange without a
                // commitment. Nothing is sent; the user is told to update the
                // other device or to use the QR code.
                info!(
                    "not starting code pairing with {} ({}): it lacks `{CAP_PAIR_COMMIT}`",
                    session.peer.name,
                    short_id(id)
                );
                st.devices.emit(Event::PairingFinished {
                    device_id: id.to_string(),
                    success: false,
                    reason: REASON_UPGRADE.into(),
                });
                return Err(Error::PairingUpgradeRequired);
            }
            let our_nonce = random_nonce();
            let request = match qr_secret.as_deref() {
                // QR: the frames from before ADR-0020. The secret came through
                // the camera, so the nonce may travel in the clear.
                Some(secret) => PairRequest {
                    nonce: our_nonce.to_vec(),
                    qr_proof: pairing::qr_proof(secret, self.identity.device_id()).to_vec(),
                    commitment: Vec::new(),
                },
                // Code: commit to the nonce, reveal it after `PairResponse`.
                None => PairRequest {
                    nonce: Vec::new(),
                    qr_proof: Vec::new(),
                    commitment: pairing::commitment(self.identity.device_id(), &our_nonce).to_vec(),
                },
            };
            st.pairings.insert(
                id.to_string(),
                PairingCtx {
                    session_id: session.id,
                    remote_ip: canonical_ip(session.remote.ip()),
                    our_nonce,
                    peer_nonce: None,
                    commitment: None,
                    initiated_by_us: true,
                    we_confirmed: false,
                    peer_confirmed: false,
                    sas: None,
                    via_qr,
                    qr_secret,
                    started,
                },
            );
            session.send(Msg::PairRequest(request));
            if let Some(rec) = st.devices.record_mut(id) {
                rec.device.pair_state = PairState::RequestedByUs;
                rec.device.sas = None;
            }
            st.devices.changed(id);
            info!(
                "pairing requested with {} ({})",
                session.peer.name,
                short_id(id)
            );
        }
        self.spawn_pairing_timeout(id.to_string(), started, PAIRING_TIMEOUT, false);
        Ok(())
    }

    pub(crate) fn on_pair_request(self: &Arc<Self>, s: &Arc<SessionHandle>, req: PairRequest) {
        let id = s.peer.device_id.clone();
        let ip = canonical_ip(s.remote.ip());
        let started = Instant::now();
        let is_qr = !req.qr_proof.is_empty();
        let commitment: Option<[u8; COMMITMENT_LEN]> = req.commitment.as_slice().try_into().ok();
        let well_formed = is_qr || commitment.is_some();
        let mut st = self.lock();

        // Simultaneous initiation: the request of the smaller device id stands.
        // When that is the peer's, our own request is dropped and we answer as
        // responder; our user asked for this pairing, so the limits for
        // requests from strangers do not apply to it.
        let mut wanted_by_user = false;
        if let Some(existing) = st.pairings.get(&id) {
            let crossing = well_formed && existing.initiated_by_us && existing.peer_nonce.is_none();
            if !crossing {
                // A repeated request while a pairing with this peer is running
                // is ignored: no answer, no count.
                debug!(
                    "PairRequest from {} while pairing with it; ignoring",
                    short_id(&id)
                );
                return;
            }
            if self.identity.device_id() < id.as_str() {
                info!(
                    "simultaneous PairRequest from {}; ours takes precedence",
                    short_id(&id)
                );
                return;
            }
            info!(
                "simultaneous PairRequest from {}; theirs takes precedence",
                short_id(&id)
            );
            st.pairings.remove(&id);
            wanted_by_user = true;
        }

        // Order of the checks: waiting time and rate, then `busy`, then
        // `upgrade`.
        //
        // A valid QR proof shows that our user put the code on the screen for
        // this device, so it is not limited. An invalid one is. A request
        // refused here is not a rejection: it does not lengthen the waiting
        // time.
        let qr_ok = is_qr
            && st
                .qr
                .as_ref()
                .is_some_and(|q| q.matches(&id, &req.qr_proof));
        if !wanted_by_user && !qr_ok {
            if st.pair_limiter.in_cooldown(ip, &id, started) {
                debug!(
                    "PairRequest from {} ({ip}): waiting time after a rejection",
                    short_id(&id)
                );
                reject(s, REASON_RATE);
                return;
            }
            if !st.pair_limiter.note_request(ip, started) {
                debug!(
                    "PairRequest from {} ({ip}): over the rate limit",
                    short_id(&id)
                );
                reject(s, REASON_RATE);
                return;
            }
        }

        // One code prompt at a time: while another peer's code request is
        // running (shown or about to be), this one is told `busy`. A QR
        // request shows no prompt and is not held up.
        if !is_qr
            && !wanted_by_user
            && st
                .pairings
                .values()
                .any(|c| !c.initiated_by_us && !c.via_qr)
        {
            reject(s, REASON_BUSY);
            return;
        }

        if !well_formed {
            // The exchange from before ADR-0020 (a bare nonce): never answered
            // with a nonce of ours.
            info!(
                "PairRequest from {} ({}) without commitment or QR proof; it must be updated",
                s.peer.name,
                short_id(&id)
            );
            reject(s, REASON_UPGRADE);
            st.devices.emit(Event::PairingFinished {
                device_id: id,
                success: false,
                reason: REASON_UPGRADE.into(),
            });
            return;
        }

        let our_nonce = random_nonce();
        let mut ctx = PairingCtx {
            session_id: s.id,
            remote_ip: ip,
            our_nonce,
            peer_nonce: None,
            commitment: None,
            initiated_by_us: false,
            we_confirmed: false,
            peer_confirmed: false,
            sas: None,
            qr_secret: None,
            via_qr: false,
            started,
        };

        if is_qr {
            let Some(peer_nonce) = nonce_from(&req.nonce) else {
                warn!(
                    "QR PairRequest from {} with bad nonce length; closing",
                    short_id(&id)
                );
                s.close();
                return;
            };
            let redeemed = qr_ok && st.qr.as_mut().is_some_and(|q| q.redeem(&id, &req.qr_proof));
            if !redeemed {
                warn!("invalid QR proof from {} ({})", s.peer.name, short_id(&id));
                reject(s, REASON_MISMATCH);
                st.pair_limiter.rejected(ip, &id, started);
                st.devices.emit(Event::PairingFinished {
                    device_id: id.clone(),
                    success: false,
                    reason: REASON_MISMATCH.into(),
                });
                reset_pair_state(&mut st, &id);
                return;
            }
            info!("QR proof from {} ({}) accepted", s.peer.name, short_id(&id));
            st.qr = None;
            ctx.peer_nonce = Some(peer_nonce);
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
            self.spawn_pairing_timeout(id, started, PAIRING_TIMEOUT, false);
            return;
        }

        // Store the commitment and answer with our nonce. Nothing is shown and
        // no event is raised until the peer's `PairReveal` matches: the device
        // keeps `PairState::None` and no SAS, so no UI draws an empty prompt.
        ctx.commitment = commitment;
        s.send(Msg::PairResponse(PairResponse {
            nonce: our_nonce.to_vec(),
            qr_accepted: false,
        }));
        st.pairings.insert(id.clone(), ctx);
        debug!(
            "PairRequest with commitment from {} ({}); waiting for the reveal",
            s.peer.name,
            short_id(&id)
        );
        drop(st);
        self.spawn_pairing_timeout(id.clone(), started, REVEAL_TIMEOUT, true);
        self.spawn_pairing_timeout(id, started, PAIRING_TIMEOUT, false);
    }

    pub(crate) fn on_pair_response(&self, s: &Arc<SessionHandle>, resp: PairResponse) {
        let id = s.peer.device_id.clone();
        let mut st = self.lock();
        let Some(ctx) = st.pairings.get_mut(&id) else {
            warn!("unexpected PairResponse from {}", short_id(&id));
            return;
        };
        if !ctx.initiated_by_us || ctx.peer_nonce.is_some() {
            warn!(
                "PairResponse from {} in wrong state; ignoring",
                short_id(&id)
            );
            return;
        }
        let Some(peer_nonce) = nonce_from(&resp.nonce) else {
            warn!(
                "PairResponse from {} with bad nonce length; closing",
                short_id(&id)
            );
            s.close();
            return;
        };
        if ctx.qr_secret.is_some() {
            if !resp.qr_accepted {
                // We sent a QR request, whose nonce travelled in the clear. It
                // must not turn into code pairing.
                warn!(
                    "{} answered a QR request without accepting the proof",
                    short_id(&id)
                );
                reject(s, REASON_MISMATCH);
                fail(&mut st, &id, REASON_MISMATCH);
                return;
            }
            ctx.peer_nonce = Some(peer_nonce);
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
        // Code pairing: the responder's nonce is fixed now, so ours may be
        // revealed. The responder checks it against the commitment.
        ctx.peer_nonce = Some(peer_nonce);
        let sas = pairing::sas(self.identity.device_id(), &ctx.our_nonce, &id, &peer_nonce);
        ctx.sas = Some(sas.clone());
        s.send(Msg::PairReveal(PairReveal {
            nonce: ctx.our_nonce.to_vec(),
        }));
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

    /// The initiator of code pairing revealed its nonce (we are the responder).
    pub(crate) fn on_pair_reveal(&self, s: &Arc<SessionHandle>, reveal: PairReveal) {
        let id = s.peer.device_id.clone();
        let mut st = self.lock();
        let Some(ctx) = st.pairings.get_mut(&id) else {
            warn!(
                "PairReveal from {} without a pending PairRequest; ignoring",
                short_id(&id)
            );
            return;
        };
        let (Some(commitment), None, false) = (ctx.commitment, ctx.peer_nonce, ctx.initiated_by_us)
        else {
            // A second reveal, or one for a pairing we started or a QR pairing.
            warn!("PairReveal from {} in wrong state; ignoring", short_id(&id));
            return;
        };
        let nonce =
            nonce_from(&reveal.nonce).filter(|n| pairing::verify_commitment(&id, n, &commitment));
        let Some(peer_nonce) = nonce else {
            warn!(
                "PairReveal from {} ({}) does not match its commitment; closing",
                s.peer.name,
                short_id(&id)
            );
            reject(s, REASON_MISMATCH);
            fail(&mut st, &id, REASON_MISMATCH);
            s.close_after_flush();
            return;
        };
        ctx.peer_nonce = Some(peer_nonce);
        let sas = pairing::sas(self.identity.device_id(), &ctx.our_nonce, &id, &peer_nonce);
        ctx.sas = Some(sas.clone());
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
        info!("pairing requested by {} ({})", s.peer.name, short_id(&id));
    }

    pub(crate) fn on_pair_confirm(&self, s: &Arc<SessionHandle>) {
        let id = s.peer.device_id.clone();
        let mut st = self.lock();
        let Some(ctx) = st.pairings.get_mut(&id) else {
            warn!("unexpected PairConfirm from {}", short_id(&id));
            return;
        };
        // As responder of code pairing the nonce is only set by a valid
        // `PairReveal`; as initiator, by `PairResponse`.
        if ctx.peer_nonce.is_none() {
            warn!(
                "PairConfirm from {} before nonce exchange; ignoring",
                short_id(&id)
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
                short_id(&id),
                reason
            );
            // The reason goes to listeners as received (`upgrade` and `rate`
            // are what the UI explains); keep it short, the peer chose it.
            let reason = if reason.is_empty() {
                REASON_USER.to_string()
            } else {
                reason.chars().take(32).collect()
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
        if ctx.peer_nonce.is_none() {
            return Err(Error::Pairing("the code is not known yet".into()));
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
            reject(&s, REASON_USER);
        }
        fail(&mut st, id, REASON_USER);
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
        info!("unpaired {}", short_id(id));
        Ok(())
    }

    pub(crate) fn on_unpair_received(&self, s: &Arc<SessionHandle>) {
        let id = s.peer.device_id.clone();
        let mut st = self.lock();
        info!("{} ({}) unpaired from us", s.peer.name, short_id(&id));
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
            fail(st, id, REASON_DISCONNECTED);
            return;
        };
        // A completed pairing clears the count of rejected requests.
        st.pair_limiter.completed(ctx.remote_ip, id);
        st.pair_limiter
            .completed(canonical_ip(session.remote.ip()), id);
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
            short_id(id),
            if ctx.via_qr { " via QR" } else { "" }
        );
    }
}
