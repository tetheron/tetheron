// SPDX-License-Identifier: GPL-3.0-or-later
//! Calls (`calls`, `calls.dial`; ADR-0015): current calls per device with
//! contact names and photos, commands with result tracking (15 s timeout →
//! `CallCommandFailed`), the incoming-call notification, ringtone and media
//! pause, missed-call notifications, and the hand-off to audio routing.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tether_i18n::{gettext, gettext_f};
use tether_proto::v1::{self as pb};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use super::calllog::CallLogSync;
use super::{device_props_changed, device_signal, lock, DeviceState, Features};
use crate::bluetooth::PeerBt;
use crate::call_tracker::{CallTracker, DesktopCallMode, Transition};
use crate::dbus::dicts::{call_dict, Dict};
use crate::dbus::short_id;
use crate::media_pause::{self, PauseBook};
use crate::notify::CallNotifAction;
use crate::ringtone::Ringtone;

/// A `CallCommand` without a `CallCommandResult` fails after this long.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);

/// Where call audio plays (`CallAudio`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallAudio {
    /// No call.
    #[default]
    None,
    /// On the phone (earpiece, speaker, other headset).
    Phone,
    /// On this PC through the HFP link.
    Pc,
}

impl CallAudio {
    /// D-Bus string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Phone => "phone",
            Self::Pc => "pc",
        }
    }
}

#[derive(Clone, Debug)]
struct PendingCommand {
    action: &'static str,
    started: Instant,
}

/// Call state of one device.
#[derive(Default)]
pub struct CallsState {
    /// Current calls (no `ENDED` entries).
    pub calls: Vec<pb::Call>,
    /// `CallState.can_control` once a state arrived.
    pub can_control: Option<bool>,
    /// `CallState.can_dial` once a state arrived.
    pub can_dial: Option<bool>,
    /// Transition detection.
    pub tracker: CallTracker,
    /// The user silenced the ringing call (no ringtone).
    pub silenced: bool,
    /// Contact photo hash → cached path.
    pub photos: HashMap<String, String>,
    pending: HashMap<String, PendingCommand>,
    /// Call log paging.
    pub log: CallLogSync,
    /// `CallAudio`.
    pub audio: CallAudio,
    /// `SetCallAudio` choice for the current calls (`Some(true)` = PC).
    pub audio_override: Option<bool>,
    /// Links/profile changed for the current call (restored afterwards).
    pub routed: Option<super::audio::Routed>,
    /// Echo canceller loaded for the current calls.
    pub echo: Option<super::audio::EchoCancel>,
    /// When the phone's HFP nodes were first seen for the current SCO link.
    pub sco_since: Option<Instant>,
    /// The phone was asked to use this PC for the current calls.
    pub asked_pc: bool,
    /// The phone was asked to take the audio back for the current calls.
    pub asked_phone: bool,
    /// The link check of the current SCO link was logged.
    pub links_reported: bool,
    /// The once-a-second audio check is running.
    pub audio_watch: bool,
    /// The phone answered a `DIAL` without a SIM with "choose a SIM": it
    /// has several and no default for calls.
    pub sim_required: bool,
    /// `ROUTE` commands sent for the user: request id → target.
    route_requests: HashMap<String, pb::AudioRoute>,
    /// The phone's `BtIdentity`.
    pub peer_bt: Option<PeerBt>,
    /// Last `BtIdentity` we sent on this session.
    pub bt_sent: Option<pb::BtIdentity>,
    /// Last emitted `BtState` / `BtAddress`.
    pub bt_state: &'static str,
    pub bt_address: String,
}

/// Desktop-wide call side effects (one ringtone, one media pause).
#[derive(Default)]
pub struct CallUi {
    ringtone: Ringtone,
    pause: PauseBook,
}

/// Parse a `SetCallAudio` target.
pub fn audio_target(s: &str) -> Option<pb::AudioRoute> {
    Some(match s {
        "pc" | "bluetooth" => pb::AudioRoute::Bluetooth,
        "phone" => pb::AudioRoute::Phone,
        "speaker" => pb::AudioRoute::Speaker,
        _ => return None,
    })
}

/// `CallCommandFailed.error` of a `DIAL` without a SIM on a phone with
/// several SIMs and no default for calls (protocol: `choose_sim`).
pub const CHOOSE_SIM: &str = "choose_sim";
/// `CallCommandFailed.error` of a `DIAL` whose SIM the phone does not have.
pub const UNKNOWN_SIM: &str = "unknown_sim";

/// Why `Dial` did not send a command.
#[derive(Debug)]
pub enum DialError {
    /// The phone has no default SIM for calls and none was given
    /// (`org.tether.Error.ChooseSim`).
    ChooseSim(String),
    /// The phone has no SIM with the given id (`org.tether.Error.UnknownSim`).
    UnknownSim(String),
    /// Anything else.
    Failed(String),
}

impl DialError {
    /// The text of the error.
    pub fn message(&self) -> &str {
        match self {
            DialError::ChooseSim(m) | DialError::UnknownSim(m) | DialError::Failed(m) => m,
        }
    }
}

/// First word of a `CallCommandResult.error` (`error:` prefix dropped).
fn error_token(error: &str) -> String {
    let e = error.trim().to_ascii_lowercase();
    let e = e.strip_prefix("error:").unwrap_or(&e).trim();
    e.split(|c: char| c == ':' || c.is_whitespace())
        .next()
        .unwrap_or_default()
        .to_string()
}

impl From<anyhow::Error> for DialError {
    fn from(e: anyhow::Error) -> Self {
        DialError::Failed(format!("{e:#}"))
    }
}

/// Whether the phone's answer to a `DIAL` means "say which SIM".
pub fn is_choose_sim(error: &str) -> bool {
    error_token(error) == CHOOSE_SIM
}

/// Whether the phone's answer to a `DIAL` means "no such SIM".
pub fn is_unknown_sim(error: &str) -> bool {
    error_token(error) == UNKNOWN_SIM
}

/// SIM of the newest call-log entry with `number` that names one.
fn last_call_sim(log: &[pb::CallLogEntry], number: &str) -> Option<i32> {
    log.iter()
        .find(|e| e.sub_id >= 0 && super::contacts::phones_match(&e.number, number))
        .map(|e| e.sub_id)
}

fn action_name(a: pb::CallAction) -> &'static str {
    match a {
        pb::CallAction::Answer => "answer",
        pb::CallAction::Reject => "reject",
        pb::CallAction::Hangup => "hangup",
        pb::CallAction::Dial => "dial",
        pb::CallAction::Mute => "mute",
        pb::CallAction::Route => "route",
        pb::CallAction::Silence => "silence",
        pb::CallAction::Unspecified => "unspecified",
    }
}

impl Features {
    // ----- resolution ------------------------------------------------------

    /// `(display_name, photo_path)` of a call: the phone's contact name, else
    /// the desktop's contacts index, else the number; photo from
    /// `photo_hash` (fetched via `BlobRequest`) or the contacts index.
    fn resolve_call(&self, dev: &DeviceState, c: &pb::Call) -> (String, String) {
        let hit = lock(&dev.contacts).lookup(&c.number);
        let name = if !c.display_name.trim().is_empty() {
            c.display_name.clone()
        } else if let Some(r) = hit.as_ref().filter(|r| !r.display_name.is_empty()) {
            r.display_name.clone()
        } else if !c.number.trim().is_empty() {
            c.number.clone()
        } else {
            // Translators: shown in place of the caller's name when the number is withheld.
            gettext("Private number")
        };
        let mut photo = String::new();
        if !c.photo_hash.is_empty() {
            if let Some(p) = lock(&dev.calls).photos.get(&c.photo_hash) {
                photo = p.clone();
            } else if let Some(p) = self.ctx.core.blob_path(&c.photo_hash) {
                photo = p.to_string_lossy().into_owned();
            }
        }
        if photo.is_empty() {
            photo = hit.map(|r| r.photo_path).unwrap_or_default();
        }
        (name, photo)
    }

    fn call_dict_for(&self, dev: &DeviceState, c: &pb::Call, audio: CallAudio) -> Dict {
        let (name, photo) = self.resolve_call(dev, c);
        let on_pc = audio == CallAudio::Pc && c.status != pb::CallStatus::Ended as i32;
        call_dict(c, &name, &photo, on_pc)
    }

    /// `Calls` property.
    pub fn call_dicts(&self, dev: &DeviceState) -> Vec<Dict> {
        let (calls, audio) = {
            let st = lock(&dev.calls);
            (st.calls.clone(), st.audio)
        };
        calls
            .iter()
            .map(|c| self.call_dict_for(dev, c, audio))
            .collect()
    }

    /// `CanControlCalls`.
    pub fn can_control_calls(&self, dev: &DeviceState) -> bool {
        self.ctx.core.feature_active(&dev.id, "calls")
            && lock(&dev.calls).can_control.unwrap_or(true)
    }

    /// `CanDial`.
    pub fn can_dial(&self, dev: &DeviceState) -> bool {
        self.ctx.core.feature_active(&dev.id, "calls.dial")
            && lock(&dev.calls).can_dial.unwrap_or(true)
    }

    // ----- frames ----------------------------------------------------------

    /// `CallState` from the phone.
    pub async fn on_call_state(&self, dev: &Arc<DeviceState>, s: &pb::CallState) {
        // Fetch contact photos we do not have yet.
        for c in &s.calls {
            if !c.photo_hash.is_empty() && !lock(&dev.calls).photos.contains_key(&c.photo_hash) {
                match self.ctx.core.request_blob(&dev.id, &c.photo_hash) {
                    Ok(Some(p)) => {
                        lock(&dev.calls)
                            .photos
                            .insert(c.photo_hash.clone(), p.to_string_lossy().into_owned());
                    }
                    Ok(None) => {}
                    Err(e) => debug!("contact photo {}: {e}", short_id(&c.photo_hash)),
                }
            }
        }
        let (transitions, audio) = {
            let mut st = lock(&dev.calls);
            st.can_control = Some(s.can_control);
            st.can_dial = Some(s.can_dial);
            st.calls = s
                .calls
                .iter()
                .filter(|c| c.status != pb::CallStatus::Ended as i32)
                .cloned()
                .collect();
            let t = st.tracker.update(&s.calls);
            if !st.tracker.any_ringing() {
                st.silenced = false;
            }
            if !st.tracker.any_call() {
                st.audio_override = None;
                st.route_requests.clear();
            }
            (t, st.audio)
        };
        debug!(
            "CallState from {}: {} call(s), transitions {:?}",
            &dev.id[..8],
            s.calls.len(),
            transitions
                .iter()
                .map(|t| match t {
                    Transition::Incoming(_) => "incoming",
                    Transition::RingingStopped(_) => "ringing-stopped",
                    Transition::Active(_) => "active",
                    Transition::Ended { missed: true, .. } => "missed",
                    Transition::Ended { .. } => "ended",
                })
                .collect::<Vec<_>>()
        );
        // Signal with the raw list (an ENDED call appears once).
        let dicts: Vec<Dict> = s
            .calls
            .iter()
            .map(|c| self.call_dict_for(dev, c, audio))
            .collect();
        device_signal!(self, &dev.id, call_state_changed(dicts));
        device_props_changed!(
            self,
            &dev.id,
            calls_changed,
            can_control_calls_changed,
            can_dial_changed
        );
        self.apply_transitions(dev, transitions).await;
        self.refresh_call_mode().await;
        let features = self.clone_arc();
        let dev2 = dev.clone();
        tokio::spawn(async move {
            features.audio_update(&dev2).await;
            features.audio_watch(&dev2);
        });
    }

    async fn apply_transitions(&self, dev: &Arc<DeviceState>, transitions: Vec<Transition>) {
        let notify = self.ctx.config.get().show_desktop_notifications;
        let phone_name = self
            .ctx
            .core
            .device(&dev.id)
            .map(|d| d.name)
            // Translators: stands in for the name of a phone when it is not known, as in "on phone".
            .unwrap_or_else(|| gettext("phone"));
        for t in transitions {
            match t {
                Transition::Incoming(c) => {
                    let (name, photo) = self.resolve_call(dev, &c);
                    info!("incoming call on {} from {name}", &dev.id[..8]);
                    let audio = lock(&dev.calls).audio;
                    device_signal!(
                        self,
                        &dev.id,
                        incoming_call(self.call_dict_for(dev, &c, audio))
                    );
                    if notify {
                        if let Some(m) = &self.ctx.mirror {
                            let detail = if name != c.number && !c.number.is_empty() {
                                // Translators: text of the notification of an incoming call: {number} is the caller's phone number, {device} the name of the phone that rings.
                                gettext_f(
                                    "{number} · on {device}",
                                    &[("number", &c.number), ("device", &phone_name)],
                                )
                            } else {
                                // Translators: text of the notification of an incoming call: {device} is the name of the phone that rings.
                                gettext_f("on {device}", &[("device", &phone_name)])
                            };
                            m.post_incoming_call(&dev.id, &c.id, &name, &detail, &photo)
                                .await;
                        }
                    }
                }
                Transition::RingingStopped(id) => {
                    if let Some(m) = &self.ctx.mirror {
                        m.close_incoming_call(&dev.id, &id).await;
                    }
                }
                Transition::Active(c) => {
                    debug!("call {} active on {}", c.id, &dev.id[..8]);
                }
                Transition::Ended { call, missed } => {
                    info!(
                        "call {} on {} ended{}",
                        call.id,
                        &dev.id[..8],
                        if missed { " (missed)" } else { "" }
                    );
                    if missed && notify {
                        if let Some(m) = &self.ctx.mirror {
                            let (name, photo) = self.resolve_call(dev, &call);
                            m.post_missed_call(&dev.id, &call.id, &name, &call.number, &photo)
                                .await;
                        }
                    }
                }
            }
        }
    }

    /// Ringtone and media pause for the whole desktop.
    pub async fn refresh_call_mode(&self) {
        let cfg = self.ctx.config.get();
        let devices: Vec<Arc<DeviceState>> = lock(&self.devices).values().cloned().collect();
        let mode = {
            let guards: Vec<_> = devices.iter().map(|d| lock(&d.calls)).collect();
            DesktopCallMode::derive(
                guards.iter().map(|g| (&g.tracker, g.silenced)),
                cfg.call_ringtone,
                cfg.pause_media_on_call,
            )
        };
        let mut ui = self.call_ui.lock().await;
        ui.ringtone.set(mode.ringtone);
        if mode.pause_media {
            let players = media_pause::list_players(&self.ctx.conn).await;
            let to_pause = ui.pause.begin(&players);
            media_pause::pause(&self.ctx.conn, &to_pause).await;
        } else if ui.pause.active() {
            let players = media_pause::list_players(&self.ctx.conn).await;
            let to_resume = ui.pause.end(&players);
            media_pause::resume(&self.ctx.conn, &to_resume).await;
        }
    }

    /// `CallCommandResult`.
    pub async fn on_call_command_result(&self, dev: &Arc<DeviceState>, r: &pb::CallCommandResult) {
        let (pending, route) = {
            let mut st = lock(&dev.calls);
            (
                st.pending.remove(&r.request_id),
                st.route_requests.remove(&r.request_id),
            )
        };
        if let (Some(route), false) = (route, r.ok) {
            debug!(
                "route {} on {}: refused ({})",
                r.request_id,
                &dev.id[..8],
                r.error
            );
            let features = self.clone_arc();
            let dev = dev.clone();
            let (rid, error) = (r.request_id.clone(), r.error.clone());
            tokio::spawn(async move { features.route_refused(&dev, &rid, route, &error).await });
            return;
        }
        match pending {
            Some(p) => {
                debug!(
                    "{} {} on {}: ok={} {} ({} ms)",
                    p.action,
                    r.request_id,
                    &dev.id[..8],
                    r.ok,
                    r.error,
                    p.started.elapsed().as_millis()
                );
                if !r.ok {
                    let err = if p.action == "dial" && is_choose_sim(&r.error) {
                        // From now on `Dial` without a SIM asks at once.
                        lock(&dev.calls).sim_required = true;
                        CHOOSE_SIM.to_string()
                    } else if p.action == "dial" && is_unknown_sim(&r.error) {
                        UNKNOWN_SIM.to_string()
                    } else if r.error.is_empty() {
                        format!("{} failed on the phone", p.action)
                    } else {
                        r.error.clone()
                    };
                    device_signal!(
                        self,
                        &dev.id,
                        call_command_failed(r.request_id.clone(), err)
                    );
                }
            }
            None => debug!("CallCommandResult {} matches no command", r.request_id),
        }
    }

    // ----- commands --------------------------------------------------------

    /// Send a `CallCommand` and track its result; returns the request id.
    fn send_call_command(
        &self,
        dev: &Arc<DeviceState>,
        mut cmd: pb::CallCommand,
    ) -> anyhow::Result<String> {
        let action = pb::CallAction::try_from(cmd.action).unwrap_or(pb::CallAction::Unspecified);
        let cap = if action == pb::CallAction::Dial {
            "calls.dial"
        } else {
            "calls"
        };
        if !self.ctx.core.feature_active(&dev.id, cap) {
            anyhow::bail!("device is not connected or does not support {cap}");
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        cmd.request_id = request_id.clone();
        lock(&dev.calls).pending.insert(
            request_id.clone(),
            PendingCommand {
                action: action_name(action),
                started: Instant::now(),
            },
        );
        if let Err(e) = self.ctx.core.call_command(&dev.id, cmd) {
            lock(&dev.calls).pending.remove(&request_id);
            return Err(e.into());
        }
        let features = self.clone_arc();
        let dev = dev.clone();
        let rid = request_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(COMMAND_TIMEOUT).await;
            let timed_out = lock(&dev.calls).pending.remove(&rid);
            if let Some(p) = timed_out {
                warn!(
                    "{} {rid} on {}: no result after 15 s",
                    p.action,
                    &dev.id[..8]
                );
                device_signal!(
                    features,
                    &dev.id,
                    call_command_failed(rid, format!("{}: the phone did not answer", p.action))
                );
            }
        });
        Ok(request_id)
    }

    fn command_for(&self, call_id: &str, action: pb::CallAction) -> pb::CallCommand {
        pb::CallCommand {
            call_id: call_id.to_string(),
            action: action as i32,
            sub_id: -1,
            ..Default::default()
        }
    }

    /// The call a command applies to: `call_id` if given, else the ringing
    /// call (answer/reject/silence) or the first connected call.
    fn pick_call(
        &self,
        dev: &DeviceState,
        call_id: &str,
        prefer_ringing: bool,
    ) -> anyhow::Result<String> {
        if !call_id.is_empty() {
            return Ok(call_id.to_string());
        }
        let st = lock(&dev.calls);
        let ringing = st
            .calls
            .iter()
            .find(|c| c.status == pb::CallStatus::Ringing as i32);
        let other = st
            .calls
            .iter()
            .find(|c| c.status != pb::CallStatus::Ringing as i32);
        let pick = if prefer_ringing {
            ringing.or(other)
        } else {
            other.or(ringing)
        };
        pick.map(|c| c.id.clone())
            .ok_or_else(|| anyhow::anyhow!("no call in progress"))
    }

    /// `AnswerCall`.
    pub fn answer_call(&self, dev: &Arc<DeviceState>, call_id: &str) -> anyhow::Result<String> {
        let id = self.pick_call(dev, call_id, true)?;
        self.send_call_command(dev, self.command_for(&id, pb::CallAction::Answer))
    }

    /// `RejectCall` (not reported as missed).
    pub fn reject_call(&self, dev: &Arc<DeviceState>, call_id: &str) -> anyhow::Result<String> {
        let id = self.pick_call(dev, call_id, true)?;
        let rid = self.send_call_command(dev, self.command_for(&id, pb::CallAction::Reject))?;
        lock(&dev.calls).tracker.mark_rejected(&id);
        Ok(rid)
    }

    /// `HangUpCall`.
    pub fn hang_up_call(&self, dev: &Arc<DeviceState>, call_id: &str) -> anyhow::Result<String> {
        let id = self.pick_call(dev, call_id, false)?;
        self.send_call_command(dev, self.command_for(&id, pb::CallAction::Hangup))
    }

    /// `SilenceCall`: the phone stops ringing, and so does the PC.
    pub async fn silence_call(
        &self,
        dev: &Arc<DeviceState>,
        call_id: &str,
    ) -> anyhow::Result<String> {
        let id = self.pick_call(dev, call_id, true)?;
        let rid = self.send_call_command(dev, self.command_for(&id, pb::CallAction::Silence))?;
        lock(&dev.calls).silenced = true;
        self.refresh_call_mode().await;
        Ok(rid)
    }

    /// `Dial`. Without a SIM (`sub_id < 0`) the phone uses its default
    /// one; a phone that said it has none gets the SIM of the last call
    /// with this number, and otherwise the caller is asked to choose.
    pub fn dial(
        &self,
        dev: &Arc<DeviceState>,
        number: &str,
        sub_id: i32,
    ) -> Result<String, DialError> {
        let number = number.trim();
        if number.is_empty() {
            return Err(DialError::Failed("empty number".into()));
        }
        if !number
            .chars()
            .all(|c| c.is_ascii_digit() || "+*#,;()- .pwPW".contains(c))
        {
            return Err(DialError::Failed(format!("not a phone number: {number:?}")));
        }
        // Only a negative id means "the default": 0 is a real SIM.
        let mut sub_id = sub_id.max(-1);
        if sub_id >= 0 {
            let known = lock(&dev.misc)
                .connectivity
                .as_ref()
                .map(|c| c.sims.iter().map(|s| s.sub_id).collect::<Vec<_>>())
                .unwrap_or_default();
            if !known.is_empty() && !known.contains(&sub_id) {
                return Err(DialError::UnknownSim(format!(
                    "{UNKNOWN_SIM}: the phone has no SIM {sub_id} (see Sims)"
                )));
            }
        } else if lock(&dev.calls).sim_required {
            let log = dev.db().call_log(0, 500).unwrap_or_default();
            sub_id =
                super::misc::usable_sim(last_call_sim(&log, number), &lock(&dev.misc).connectivity);
            if sub_id < 0 {
                return Err(DialError::ChooseSim(format!(
                    "{CHOOSE_SIM}: the phone has no default SIM for calls; choose one (see Sims)"
                )));
            }
        }
        Ok(self.send_call_command(
            dev,
            pb::CallCommand {
                action: pb::CallAction::Dial as i32,
                number: number.to_string(),
                sub_id,
                ..Default::default()
            },
        )?)
    }

    /// `SetCallMuted`.
    pub fn set_call_muted(
        &self,
        dev: &Arc<DeviceState>,
        call_id: &str,
        muted: bool,
    ) -> anyhow::Result<String> {
        let id = self.pick_call(dev, call_id, false)?;
        let mut cmd = self.command_for(&id, pb::CallAction::Mute);
        cmd.on = muted;
        self.send_call_command(dev, cmd)
    }

    /// `SetCallAudio(call_id, pc|phone|speaker)`.
    pub async fn set_call_audio(
        &self,
        dev: &Arc<DeviceState>,
        call_id: &str,
        target: &str,
    ) -> anyhow::Result<String> {
        let route = audio_target(target)
            .ok_or_else(|| anyhow::anyhow!("target must be pc, phone or speaker"))?;
        let id = self.pick_call(dev, call_id, false)?;
        if route == pb::AudioRoute::Bluetooth {
            let state = self.bt_state(dev);
            if state != "connected" {
                anyhow::bail!("Bluetooth hands-free is not connected (BtState = {state})");
            }
        }
        {
            let mut st = lock(&dev.calls);
            st.audio_override = Some(route == pb::AudioRoute::Bluetooth);
            // This command is the request; the watcher need not repeat it.
            st.asked_pc = true;
            st.asked_phone = true;
        }
        let rid = self.request_route(dev, &id, route)?;
        let features = self.clone_arc();
        let dev = dev.clone();
        tokio::spawn(async move { features.audio_update(&dev).await });
        Ok(rid)
    }

    /// Send a tracked `ROUTE`; a refusal ends in [`Self::route_refused`].
    pub(super) fn request_route(
        &self,
        dev: &Arc<DeviceState>,
        call_id: &str,
        route: pb::AudioRoute,
    ) -> anyhow::Result<String> {
        let mut cmd = self.command_for(call_id, pb::CallAction::Route);
        cmd.route = route as i32;
        let rid = self.send_call_command(dev, cmd)?;
        lock(&dev.calls).route_requests.insert(rid.clone(), route);
        Ok(rid)
    }

    /// Desktop notification actions (Answer / Decline / Call back).
    pub fn spawn_call_actions(self: &Arc<Self>, mut rx: mpsc::UnboundedReceiver<CallNotifAction>) {
        let me = self.clone();
        tokio::spawn(async move {
            while let Some(a) = rx.recv().await {
                let (device_id, res) = match &a {
                    CallNotifAction::Answer { device_id, call_id } => (
                        device_id.clone(),
                        me.device(device_id)
                            .and_then(|d| me.answer_call(&d, call_id)),
                    ),
                    CallNotifAction::Decline { device_id, call_id } => (
                        device_id.clone(),
                        me.device(device_id)
                            .and_then(|d| me.reject_call(&d, call_id)),
                    ),
                    CallNotifAction::CallBack { device_id, number } => (
                        device_id.clone(),
                        me.device(device_id).and_then(|d| {
                            me.dial(&d, number, -1)
                                .map_err(|e| anyhow::anyhow!(e.message().to_string()))
                        }),
                    ),
                };
                match res {
                    Ok(rid) => debug!("notification action {a:?} → {rid}"),
                    Err(e) => {
                        warn!("notification action {a:?}: {e:#}");
                        device_signal!(
                            me,
                            &device_id,
                            call_command_failed(String::new(), e.to_string())
                        );
                    }
                }
            }
        });
    }

    // ----- lifecycle -------------------------------------------------------

    /// Session up: announce what the phone supports.
    pub async fn calls_on_connected(&self, dev: &Arc<DeviceState>) {
        {
            let mut st = lock(&dev.calls);
            st.can_control = None;
            st.can_dial = None;
            st.bt_sent = None;
            st.peer_bt = None;
        }
        device_props_changed!(self, &dev.id, can_control_calls_changed, can_dial_changed);
        self.start_call_log_sync(dev).await;
        self.bt_refresh_device(dev, true).await;
    }

    /// Session down: every call ends locally, pending commands fail.
    pub async fn calls_on_disconnected(&self, dev: &Arc<DeviceState>) {
        let (transitions, pending, had_calls) = {
            let mut st = lock(&dev.calls);
            let t = st.tracker.reset();
            let pending: Vec<String> = st.pending.drain().map(|(k, _)| k).collect();
            let had = !st.calls.is_empty();
            st.calls.clear();
            st.can_control = None;
            st.can_dial = None;
            st.silenced = false;
            st.sim_required = false;
            st.audio_override = None;
            st.route_requests.clear();
            st.peer_bt = None;
            st.bt_sent = None;
            (t, pending, had)
        };
        self.calllog_on_disconnected(dev);
        for rid in pending {
            device_signal!(
                self,
                &dev.id,
                call_command_failed(rid, "the phone disconnected".to_string())
            );
        }
        self.apply_transitions(dev, transitions).await;
        if had_calls {
            device_signal!(self, &dev.id, call_state_changed(Vec::<Dict>::new()));
        }
        device_props_changed!(
            self,
            &dev.id,
            calls_changed,
            can_control_calls_changed,
            can_dial_changed
        );
        self.refresh_call_mode().await;
        self.audio_update(dev).await;
        self.bt_refresh_device(dev, false).await;
    }

    /// A contact photo arrived.
    pub async fn calls_on_blob_received(&self, hash: &str, path: &std::path::Path) {
        let devices: Vec<Arc<DeviceState>> = lock(&self.devices).values().cloned().collect();
        for dev in devices {
            let wanted = {
                let mut st = lock(&dev.calls);
                if st.calls.iter().any(|c| c.photo_hash == hash) {
                    st.photos
                        .insert(hash.to_string(), path.to_string_lossy().into_owned());
                    true
                } else {
                    false
                }
            };
            if wanted {
                let dicts = self.call_dicts(&dev);
                device_signal!(self, &dev.id, call_state_changed(dicts));
                device_props_changed!(self, &dev.id, calls_changed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sim_answers_of_a_dial_are_recognised() {
        for e in [
            "choose_sim",
            "CHOOSE_SIM: 2 SIMs",
            "error:choose_sim",
            " choose_sim ",
        ] {
            assert!(is_choose_sim(e), "{e}");
            assert!(!is_unknown_sim(e), "{e}");
        }
        for e in ["unknown_sim", "unknown_sim: 7"] {
            assert!(is_unknown_sim(e), "{e}");
        }
        for e in [
            "",
            "permission denied",
            "no sim",
            "choose_simulation",
            "choose a sim",
        ] {
            assert!(!is_choose_sim(e) && !is_unknown_sim(e), "{e}");
        }
    }

    #[test]
    fn last_call_sim_matches_the_number_newest_first() {
        let entry = |number: &str, sub_id: i32| pb::CallLogEntry {
            number: number.into(),
            sub_id,
            ..Default::default()
        };
        // Newest first, as the cache returns it.
        let log = vec![
            entry("+49 151 1111111", 3),
            entry("0151 2222222", -1),
            entry("+49 151 2222222", 1),
            entry("+49 151 2222222", 2),
        ];
        assert_eq!(last_call_sim(&log, "+491512222222"), Some(1));
        assert_eq!(last_call_sim(&log, "01511111111"), Some(3));
        assert_eq!(last_call_sim(&log, "+49 151 3333333"), None);
    }

    #[test]
    fn targets_and_names() {
        assert_eq!(audio_target("pc"), Some(pb::AudioRoute::Bluetooth));
        assert_eq!(audio_target("phone"), Some(pb::AudioRoute::Phone));
        assert_eq!(audio_target("speaker"), Some(pb::AudioRoute::Speaker));
        assert_eq!(audio_target("loud"), None);
        assert_eq!(CallAudio::default().as_str(), "none");
        assert_eq!(CallAudio::Pc.as_str(), "pc");
        assert_eq!(action_name(pb::CallAction::Hangup), "hangup");
    }
}
