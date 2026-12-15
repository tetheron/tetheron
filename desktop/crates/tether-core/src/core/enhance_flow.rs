// SPDX-License-Identifier: GPL-3.0-or-later
//! Milestone 4.1 frames on the control connection (enhanced tier; ADR-0016):
//! `AdbLink`, `AdbWifiState`, `AdbWifiRequest` (capability `enhance`) and the
//! Milestone 4.2 app list (`AppListRequest`, `AppList`, `AppListChanged`,
//! capability `apps`). The
//! core only gates and forwards them; adb, linking and the shell helper live
//! in the daemon.

use std::sync::Arc;

use tether_proto::v1::envelope::Msg;
use tether_proto::v1::{self as pb};
use tracing::debug;

use super::{Core, Inner};
use crate::device::{Event, PeerRequest};
use crate::error::{Error, Result};
use crate::pairing::short_id;
use crate::session::{msg_name, required_capability, SessionHandle};

impl Inner {
    /// Enhanced tier frames. Only reached on paired sessions (the caller
    /// drops everything else from unpaired peers); processed only when both
    /// sides announced `enhance`.
    pub(crate) fn on_enhance_frame(self: &Arc<Self>, s: &Arc<SessionHandle>, msg: Msg) {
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
        match msg {
            Msg::AdbLink(link) => self.emit_feature(Event::AdbLink {
                device_id,
                token: link.token,
            }),
            Msg::AdbWifiState(state) => self.emit_feature(Event::AdbWifiState { device_id, state }),
            Msg::AdbWifiRequest(r) => self.emit_feature(Event::PeerRequest {
                device_id,
                request: PeerRequest::AdbWifi(r),
            }),
            Msg::AppList(list) => self.emit_feature(Event::AppList { device_id, list }),
            Msg::AppListChanged(_) => self.emit_feature(Event::AppListChanged { device_id }),
            Msg::AppListRequest(_) => self.emit_feature(Event::PeerRequest {
                device_id,
                request: PeerRequest::AppList,
            }),
            other => debug!("on_enhance_frame: unexpected {}", msg_name(Some(&other))),
        }
    }
}

/// Typed send helpers for the enhanced tier. Each fails with
/// [`crate::Error::Unsupported`] when the peer lacks `enhance`,
/// [`crate::Error::NotConnected`] without a session and
/// [`crate::Error::Pairing`] on a session that is not paired.
impl Core {
    fn send_enhance(&self, id: &str, msg: Msg) -> Result<()> {
        let paired = self
            .inner
            .lock()
            .session_for(id)
            .ok_or_else(|| Error::NotConnected(id.into()))?
            .is_paired();
        if !paired {
            return Err(Error::Pairing("device is not paired".into()));
        }
        self.send(id, msg)
    }

    /// `AdbWifiRequest{enable}`: ask the app to switch Wireless debugging.
    pub fn adb_wifi_request(&self, id: &str, enable: bool) -> Result<()> {
        self.send_enhance(id, Msg::AdbWifiRequest(pb::AdbWifiRequest { enable }))
    }

    /// `AppListRequest` (`apps`): the phone answers with `AppList`.
    pub fn request_app_list(&self, id: &str) -> Result<()> {
        self.send_enhance(id, Msg::AppListRequest(pb::AppListRequest {}))
    }

    /// Phone role (tests, `fake_phone`): answer with the launchable apps.
    pub fn send_app_list(&self, id: &str, list: pb::AppList) -> Result<()> {
        self.send_enhance(id, Msg::AppList(list))
    }

    /// Phone role (tests, `fake_phone`): the installed apps changed.
    pub fn send_app_list_changed(&self, id: &str) -> Result<()> {
        self.send_enhance(id, Msg::AppListChanged(pb::AppListChanged {}))
    }

    /// Phone role (tests, `fake_phone`): echo an adb link token.
    pub fn send_adb_link(&self, id: &str, token: &str) -> Result<()> {
        self.send_enhance(
            id,
            Msg::AdbLink(pb::AdbLink {
                token: token.to_string(),
            }),
        )
    }

    /// Phone role (tests, `fake_phone`): push `AdbWifiState`.
    pub fn send_adb_wifi_state(&self, id: &str, state: pb::AdbWifiState) -> Result<()> {
        self.send_enhance(id, Msg::AdbWifiState(state))
    }
}
