// SPDX-License-Identifier: GPL-3.0-or-later
//! Milestone 3 frames (calls, call log, Bluetooth identity; ADR-0015):
//! inbound capability gating, typed events and send helpers. Call state,
//! the call log cache, Bluetooth and audio routing live in the daemon.

use std::sync::Arc;

use tether_proto::v1::envelope::Msg;
use tether_proto::v1::{self as pb};
use tracing::debug;

use super::{Core, Inner};
use crate::device::{Event, PeerRequest};
use crate::error::Result;
use crate::pairing::short_id;
use crate::session::{msg_name, required_capability, SessionHandle};

/// Highest `CallLogRequest.limit` the phone honours (docs/reference/protocol.md).
pub const CALL_LOG_MAX_LIMIT: u32 = 500;

impl Inner {
    /// Whether we announced `capability` in our own `Hello`.
    pub(crate) fn we_have_capability(&self, capability: &str) -> bool {
        self.cfg.capabilities.iter().any(|c| c == capability)
    }

    /// Calls, call log and Bluetooth frames. A feature is active only when
    /// both sides list its capability; frames for an inactive feature are
    /// dropped (a phone may still send them, e.g. after a permission change
    /// that the desktop's per-session view does not know about yet).
    pub(crate) fn on_call_frame(self: &Arc<Self>, s: &Arc<SessionHandle>, msg: Msg) {
        if let Some(cap) = required_capability(&msg) {
            if !self.we_have_capability(cap) || !s.has_capability(cap) {
                debug!(
                    "{} from {} ignored: capability {cap} not shared",
                    msg_name(Some(&msg)),
                    short_id(&s.peer.device_id)
                );
                return;
            }
        }
        let device_id = s.peer.device_id.clone();
        let request = |request: PeerRequest| {
            self.emit_feature(Event::PeerRequest {
                device_id: device_id.clone(),
                request,
            })
        };
        match msg {
            Msg::CallState(state) => self.emit_feature(Event::CallState {
                device_id: device_id.clone(),
                state,
            }),
            Msg::CallCommandResult(result) => self.emit_feature(Event::CallCommandResult {
                device_id: device_id.clone(),
                result,
            }),
            Msg::CallLog(log) => self.emit_feature(Event::CallLog {
                device_id: device_id.clone(),
                log,
            }),
            Msg::CallLogChanged(changed) => self.emit_feature(Event::CallLogChanged {
                device_id: device_id.clone(),
                changed,
            }),
            Msg::BtIdentity(identity) => self.emit_feature(Event::BtIdentity {
                device_id: device_id.clone(),
                identity,
            }),
            Msg::CallCommand(c) => request(PeerRequest::CallCommand(c)),
            Msg::CallLogRequest(r) => request(PeerRequest::CallLog(r)),
            Msg::BtRequest(r) => request(PeerRequest::Bt(r)),
            other => debug!("on_call_frame: unexpected {}", msg_name(Some(&other))),
        }
    }
}

/// Typed send helpers for Milestone 3. Each fails with
/// [`crate::Error::Unsupported`] when the peer lacks the capability (`calls`,
/// or `calls.dial` for `DIAL`; `calllog`; `bluetooth`) and
/// [`crate::Error::NotConnected`] without a session.
impl Core {
    /// Whether a Milestone 3 feature is usable with `id` right now: both
    /// sides announced `capability` on the live session.
    pub fn feature_active(&self, id: &str, capability: &str) -> bool {
        self.inner.we_have_capability(capability) && self.peer_has_capability(id, capability)
    }

    /// `CallCommand` (`calls`; `DIAL` needs `calls.dial`).
    pub fn call_command(&self, id: &str, cmd: pb::CallCommand) -> Result<()> {
        self.send(id, Msg::CallCommand(cmd))
    }

    /// `CallLogRequest` (`calllog`); `limit` is clamped to 1..=500.
    pub fn request_call_log(&self, id: &str, mut req: pb::CallLogRequest) -> Result<()> {
        req.limit = req.limit.clamp(1, CALL_LOG_MAX_LIMIT);
        self.send(id, Msg::CallLogRequest(req))
    }

    /// `BtIdentity` (`bluetooth`).
    pub fn send_bt_identity(&self, id: &str, identity: pb::BtIdentity) -> Result<()> {
        self.send(id, Msg::BtIdentity(identity))
    }

    /// `BtRequest{kind}` (`bluetooth`).
    pub fn bt_request(&self, id: &str, kind: pb::bt_request::Kind) -> Result<()> {
        self.send(id, Msg::BtRequest(pb::BtRequest { kind: kind as i32 }))
    }

    /// Phone role (tests, `fake_phone`): push `CallState`.
    pub fn send_call_state(&self, id: &str, state: pb::CallState) -> Result<()> {
        self.send(id, Msg::CallState(state))
    }
}
