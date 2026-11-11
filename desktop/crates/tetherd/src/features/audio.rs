// SPDX-License-Identifier: GPL-3.0-or-later
//! Call audio routing with PipeWire's command-line tools (ADR-0015): when
//! a call connects and audio should play on the PC, select the phone card's
//! call profile (`wpctl set-profile`, falling back to `pw-cli`), wait up to
//! 3 s for the HFP nodes and link them to the default sink/source with
//! `pw-link`; restore the profile and remove our links when the calls end.
//! The graph logic is in [`crate::pipewire`]. Any failure leaves
//! `CallAudio = phone`.

use std::sync::Arc;
use std::time::Duration;

use tether_proto::v1::{self as pb};
use tracing::{debug, info, warn};

use super::calls::CallAudio;
use super::{device_props_changed, lock, DeviceState, Features};
use crate::pipewire::{self, Graph};

/// Wait this long for the HFP nodes after selecting the profile.
pub const HFP_NODE_TIMEOUT: Duration = Duration::from_secs(3);
/// Upper bound for one tool invocation.
const TOOL_TIMEOUT: Duration = Duration::from_secs(5);

/// What we changed for a routed call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Routed {
    /// Phone address.
    pub mac: String,
    /// PipeWire device id of the phone card.
    pub card_id: u32,
    /// Profile index before we switched (restored afterwards).
    pub prev_profile: Option<u32>,
    /// `(output_port, input_port)` links we created.
    pub links: Vec<(u32, u32)>,
}

async fn run(prog: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = tokio::time::timeout(
        TOOL_TIMEOUT,
        tokio::process::Command::new(prog)
            .args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| anyhow::anyhow!("{prog} timed out"))?
    .map_err(|e| anyhow::anyhow!("{prog}: {e}"))?;
    if !out.status.success() {
        anyhow::bail!(
            "{prog} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Current PipeWire graph via `pw-dump`.
pub async fn pw_dump() -> anyhow::Result<Graph> {
    let json = run("pw-dump", &[]).await?;
    pipewire::parse_dump(&json)
}

async fn set_profile(card: u32, index: u32) -> anyhow::Result<()> {
    let (c, i) = (card.to_string(), index.to_string());
    match run("wpctl", &["set-profile", &c, &i]).await {
        Ok(_) => Ok(()),
        Err(e) => {
            debug!("wpctl set-profile failed ({e}); trying pw-cli");
            let param = format!("{{ index: {index}, save: false }}");
            run("pw-cli", &["s", &c, "Profile", &param])
                .await
                .map(|_| ())
        }
    }
}

/// Switch the card, wait for the HFP nodes, create the missing links.
pub async fn route_to_pc(mac: &str) -> anyhow::Result<Routed> {
    let graph = pw_dump().await?;
    let card = graph
        .bluez_card(mac)
        .ok_or_else(|| anyhow::anyhow!("no PipeWire card for {mac} (is the phone connected?)"))?;
    if !pipewire::has_call_profile(card) {
        anyhow::bail!("the phone's card offers no call profile (HFP not connected?)");
    }
    let mut routed = Routed {
        mac: mac.to_string(),
        card_id: card.id,
        ..Default::default()
    };
    if let Some(p) = pipewire::choose_call_profile(card) {
        info!(
            "switching {} to profile {} ({})",
            card.name, p.name, p.index
        );
        routed.prev_profile = card.current_profile.as_ref().map(|c| c.index);
        set_profile(card.id, p.index).await?;
    }
    let deadline = tokio::time::Instant::now() + HFP_NODE_TIMEOUT;
    let graph = loop {
        let g = pw_dump().await?;
        let h = g.hfp_nodes(mac);
        if h.source.is_some() || h.sink.is_some() {
            break g;
        }
        if tokio::time::Instant::now() >= deadline {
            restore(&routed).await;
            anyhow::bail!("no HFP node appeared within 3 s");
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    let plan = graph.plan_links(mac);
    debug!(
        "call audio links: create {:?}, existing {:?}",
        plan.create, plan.existing
    );
    for (o, i) in &plan.create {
        match run("pw-link", &[&o.to_string(), &i.to_string()]).await {
            Ok(_) => routed.links.push((*o, *i)),
            Err(e) => warn!("pw-link {o} {i}: {e}"),
        }
    }
    if routed.links.is_empty() && plan.existing.is_empty() {
        restore(&routed).await;
        anyhow::bail!("could not link the phone's HFP nodes to the default sink/source");
    }
    Ok(routed)
}

/// Remove our links and put the previous profile back.
pub async fn restore(r: &Routed) {
    for (o, i) in &r.links {
        if let Err(e) = run("pw-link", &["-d", &o.to_string(), &i.to_string()]).await {
            debug!("pw-link -d {o} {i}: {e}");
        }
    }
    if let Some(p) = r.prev_profile {
        if let Err(e) = set_profile(r.card_id, p).await {
            warn!("cannot restore the phone's audio profile: {e}");
        }
    }
}

impl Features {
    /// Bring routing in line with the call state: route to the PC when a call
    /// is connected, the user wants it (`SetCallAudio pc` or `CallAudioOnPc`)
    /// and Bluetooth hands-free is up; otherwise make sure nothing of ours
    /// stays linked. Serialised per device.
    pub async fn audio_update(&self, dev: &Arc<DeviceState>) {
        let _serial = dev.audio_lock.lock().await;
        let cfg = self.ctx.config.get();
        let bt_ok = self.bt_state(dev) == "connected";
        let mac = lock(&dev.calls).bt_address.clone();
        let (any_call, connected, want_pc, failed, routed, call) = {
            let st = lock(&dev.calls);
            let connected = st.tracker.any_connected();
            let want = st.audio_override.unwrap_or(cfg.call_audio_on_pc);
            let call = st
                .calls
                .iter()
                .find(|c| c.status != pb::CallStatus::Ringing as i32)
                .cloned();
            (
                st.tracker.any_call(),
                connected,
                want && bt_ok && !mac.is_empty(),
                st.audio_failed,
                st.routed.clone(),
                call,
            )
        };
        let mut new_audio = if any_call {
            CallAudio::Phone
        } else {
            CallAudio::None
        };
        if any_call && connected && want_pc && routed.is_none() && !failed {
            // Ask the phone to use us (Telecom usually does this by itself).
            if let Some(c) = call.filter(|c| c.route != pb::AudioRoute::Bluetooth as i32) {
                let cmd = pb::CallCommand {
                    call_id: c.id.clone(),
                    action: pb::CallAction::Route as i32,
                    route: pb::AudioRoute::Bluetooth as i32,
                    sub_id: -1,
                    ..Default::default()
                };
                if let Err(e) = self.ctx.core.call_command(&dev.id, cmd) {
                    debug!("ROUTE bluetooth: {e}");
                }
            }
            match route_to_pc(&mac).await {
                Ok(r) => {
                    info!(
                        "call audio of {} on the PC ({} link(s))",
                        &dev.id[..8],
                        r.links.len()
                    );
                    lock(&dev.calls).routed = Some(r);
                    new_audio = CallAudio::Pc;
                }
                Err(e) => {
                    warn!("call audio stays on the phone: {e:#}");
                    lock(&dev.calls).audio_failed = true;
                }
            }
        } else if let Some(r) = routed {
            if !any_call || !want_pc {
                info!("restoring audio routing of {}", &dev.id[..8]);
                restore(&r).await;
                lock(&dev.calls).routed = None;
            } else {
                new_audio = CallAudio::Pc;
            }
        }
        let changed = {
            let mut st = lock(&dev.calls);
            let changed = st.audio != new_audio;
            st.audio = new_audio;
            changed
        };
        if changed {
            debug!("CallAudio of {} = {}", &dev.id[..8], new_audio.as_str());
            device_props_changed!(self, &dev.id, call_audio_changed, calls_changed);
        }
    }
}
