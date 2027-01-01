// SPDX-License-Identifier: GPL-3.0-or-later
//! Call audio routing with PipeWire's command-line tools (ADR-0015).
//!
//! The phone decides where a call's audio goes: it opens the SCO link to
//! this PC (hands-free unit) or closes it. PipeWire creates the phone's HFP
//! stream nodes while that link is up and removes them when it goes away, so
//! "the HFP nodes exist" is the ground truth for `CallAudio = pc`. While a
//! call is live [`Features::audio_update`] runs once a second and:
//!
//! - reports `CallAudio` from the graph;
//! - asks the phone once per call to use this PC when the user wants PC
//!   audio and the SCO link is not up (`ROUTE bluetooth`);
//! - makes sure both directions are linked: WirePlumber links the stream
//!   nodes itself, we add what is still missing after a grace period;
//! - runs PipeWire's echo canceller ([`EchoCancel`]) when the call uses the
//!   PC's own speakers and microphone, and feeds the phone from it, so the
//!   caller does not hear themselves and the phone does not mute us;
//! - closes the SCO link from our side ([`drop_sco`]) when the audio should
//!   go back to the phone and the phone cannot switch by itself.
//!
//! The PC cannot open the SCO link (PipeWire 1.0 has no node to start
//! without it), so "back to this PC" always needs the phone to act.
//! The graph logic is in [`crate::pipewire`].

use std::sync::Arc;
use std::time::{Duration, Instant};

use tether_proto::v1::{self as pb};
use tracing::{debug, info, warn};

use super::calls::CallAudio;
use super::{device_props_changed, device_signal, lock, DeviceState, Features};
use crate::pipewire::{self, Graph};

/// How often the graph is checked while a call is live.
pub const WATCH_INTERVAL: Duration = Duration::from_secs(1);
/// WirePlumber links the HFP stream nodes itself (it may first wait 2 s for
/// a remembered target); only after this long do we add missing links.
pub const LINK_GRACE: Duration = Duration::from_millis(2500);
/// How long the phone card stays off when we close the SCO link.
const SCO_DROP_TIMEOUT: Duration = Duration::from_secs(3);
/// Upper bound for one tool invocation.
const TOOL_TIMEOUT: Duration = Duration::from_secs(5);

/// Node name of the echo canceller's virtual microphone.
pub const EC_SOURCE: &str = "tether_call_mic";

/// The echo canceller of a call: PipeWire's `module-echo-cancel` (WebRTC) in
/// monitor mode, hosted by a small `pipewire -c <conf>` child process. It
/// records the default source, takes what the default sink plays (its
/// monitor) as the reference and offers [`EC_SOURCE`]: the microphone with
/// the caller's voice removed. Only the microphone side of the call is
/// moved to it; the caller's voice keeps playing on the default sink.
/// Without it the phone hears its own audio come back from our speakers and
/// its echo suppressor cuts our side of the conversation.
///
/// `child = None` means starting failed for this call (not retried).
#[derive(Debug, Default)]
pub struct EchoCancel {
    /// The hosting process; killed when dropped.
    pub child: Option<tokio::process::Child>,
    /// HFP node ids already pointed at [`EC_SOURCE`].
    pub targeted: Vec<u32>,
}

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

/// Add the links that are still missing between the phone's HFP nodes and
/// the default sink/source. Returns how many were created.
async fn ensure_links(graph: &Graph, mac: &str, routed: &mut Routed) -> usize {
    let plan = graph.plan_links(mac);
    let mut made = 0;
    for (o, i) in &plan.create {
        match run("pw-link", &[&o.to_string(), &i.to_string()]).await {
            Ok(_) => {
                routed.links.push((*o, *i));
                made += 1;
            }
            Err(e) => warn!("pw-link {o} {i}: {e}"),
        }
    }
    if made > 0 {
        info!(
            "call audio: created {made} missing link(s) {:?} (already linked: {:?})",
            plan.create, plan.existing
        );
    }
    made
}

/// Remove our links and put the previous profile back.
pub async fn restore(r: &Routed) {
    for (o, i) in &r.links {
        // The HFP nodes (and their links) are usually gone already.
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

/// Close the SCO link from the hands-free side, which makes the phone take
/// the call audio back (the HFP "transfer to the phone" a car kit does):
/// switch the phone card off until the HFP nodes are gone, then select the
/// previous profile again so the phone can route a later call to us.
pub async fn drop_sco(mac: &str) -> anyhow::Result<()> {
    let graph = pw_dump().await?;
    let card = graph
        .bluez_card(mac)
        .ok_or_else(|| anyhow::anyhow!("no PipeWire card for {mac}"))?;
    if !graph.hfp_nodes(mac).any() {
        return Ok(());
    }
    let off = card
        .profiles
        .iter()
        .find(|p| p.name == "off")
        .ok_or_else(|| anyhow::anyhow!("the phone's card has no off profile"))?;
    let back = card
        .current_profile
        .as_ref()
        .filter(|p| p.name != "off")
        .or_else(|| pipewire::choose_call_profile(card))
        .map(|p| p.index);
    info!("closing the Bluetooth call audio link of {}", card.name);
    set_profile(card.id, off.index).await?;
    let deadline = Instant::now() + SCO_DROP_TIMEOUT;
    let mut gone = false;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Ok(g) = pw_dump().await {
            if !g.hfp_nodes(mac).any() {
                gone = true;
                break;
            }
        }
    }
    // Give the phone a moment to notice before it may reconnect audio.
    tokio::time::sleep(Duration::from_millis(500)).await;
    if let Some(p) = back {
        set_profile(card.id, p).await?;
    }
    if !gone {
        anyhow::bail!("the Bluetooth call audio link did not close");
    }
    Ok(())
}

/// Where the echo canceller's configuration is written.
fn echo_conf_path() -> std::path::PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("tether-echo-cancel.conf")
}

/// `pipewire -c` configuration for the echo canceller.
fn echo_conf(source: &str, sink: &str) -> String {
    format!(
        r#"# Written by tetherd for the duration of a call.
context.properties = {{
    log.level = 2
}}
context.spa-libs = {{
    audio.convert.* = audioconvert/libspa-audioconvert
    support.*       = support/libspa-support
}}
context.modules = [
    {{ name = libpipewire-module-rt
        args = {{ nice.level = -11 }}
        flags = [ ifexists nofail ]
    }}
    {{ name = libpipewire-module-protocol-native }}
    {{ name = libpipewire-module-client-node }}
    {{ name = libpipewire-module-adapter }}
    {{ name = libpipewire-module-echo-cancel
        args = {{
            library.name = aec/libspa-aec-webrtc
            monitor.mode = true
            audio.channels = 1
            audio.position = [ MONO ]
            capture.props = {{
                node.name = "{EC_SOURCE}_capture"
                target.object = "{source}"
            }}
            source.props = {{
                node.name = "{EC_SOURCE}"
                node.description = "Tetheron call microphone (echo cancelled)"
                priority.session = 1
            }}
            sink.props = {{
                node.name = "tether_call_reference"
                target.object = "{sink}"
            }}
        }}
    }}
]
"#
    )
}

/// Start the echo canceller on the current default source and sink.
async fn echo_start(graph: &Graph, mac: &str) -> anyhow::Result<EchoCancel> {
    let (Some(source), Some(sink)) = (graph.default_source(mac), graph.default_sink(mac)) else {
        anyhow::bail!("no default source or sink");
    };
    let conf = echo_conf_path();
    let conf_arg = conf.to_string_lossy().into_owned();
    // One a crashed daemon left behind (ours die with us).
    let _ = run("pkill", &["-f", &format!("pipewire -c {conf_arg}")]).await;
    tokio::fs::write(&conf, echo_conf(&source.name, &sink.name)).await?;
    let child = tokio::process::Command::new("pipewire")
        .args(["-c", &conf_arg])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| anyhow::anyhow!("pipewire: {e}"))?;
    info!(
        "echo canceller started on {} (reference: {})",
        source.name, sink.name
    );
    Ok(EchoCancel {
        child: Some(child),
        targeted: Vec::new(),
    })
}

/// Point the phone's HFP microphone node at the echo-cancelled source
/// (WirePlumber moves the links) once that exists.
async fn echo_target(graph: &Graph, mac: &str, ec: &mut EchoCancel) {
    if ec.child.is_none() || !graph.has_node(EC_SOURCE) {
        return;
    }
    let Some(node) = graph.hfp_nodes(mac).sink else {
        return;
    };
    if ec.targeted.contains(&node.id) {
        return;
    }
    match run(
        "pw-metadata",
        &[&node.id.to_string(), "target.object", EC_SOURCE],
    )
    .await
    {
        Ok(_) => {
            info!("call audio: {} now records {EC_SOURCE}", node.name);
            ec.targeted.push(node.id);
        }
        Err(e) => warn!("pw-metadata {} target.object {EC_SOURCE}: {e}", node.id),
    }
}

/// Stop the echo canceller; the stream falls back to the default source.
pub async fn echo_stop(mut ec: EchoCancel) {
    if let Some(mut child) = ec.child.take() {
        match child.kill().await {
            Ok(()) => info!("echo canceller stopped"),
            Err(e) => debug!("stopping the echo canceller: {e}"),
        }
        let _ = tokio::fs::remove_file(echo_conf_path()).await;
    }
}

impl Features {
    /// Bring `CallAudio` and the PipeWire links in line with the call state
    /// and the graph (see the module docs). Serialised per device; cheap
    /// when there is no call.
    pub async fn audio_update(&self, dev: &Arc<DeviceState>) {
        let _serial = dev.audio_lock.lock().await;
        let cfg = self.ctx.config.get();
        let bt_ok = self.bt_state(dev) == "connected";
        let (mac, any_call, connected, want_pc, call, mut routed, mut echo) = {
            let mut st = lock(&dev.calls);
            let call = st
                .calls
                .iter()
                .find(|c| c.status != pb::CallStatus::Ringing as i32)
                .cloned();
            (
                st.bt_address.clone(),
                st.tracker.any_call(),
                st.tracker.any_connected(),
                st.audio_override.unwrap_or(cfg.call_audio_on_pc),
                call,
                st.routed.take(),
                st.echo.take(),
            )
        };
        let mut new_audio = CallAudio::None;
        if !any_call {
            if let Some(ec) = echo.take() {
                echo_stop(ec).await;
            }
            if let Some(r) = routed.take() {
                info!("restoring audio routing of {}", &dev.id[..8]);
                restore(&r).await;
            }
            let mut st = lock(&dev.calls);
            st.sco_since = None;
            st.asked_pc = false;
            st.asked_phone = false;
            st.links_reported = false;
        } else {
            new_audio = CallAudio::Phone;
            let graph = if bt_ok && !mac.is_empty() {
                match pw_dump().await {
                    Ok(g) => Some(g),
                    Err(e) => {
                        debug!("call audio: {e:#}");
                        None
                    }
                }
            } else {
                None
            };
            let sco_up = graph.as_ref().is_some_and(|g| g.hfp_nodes(&mac).any());
            if let (Some(g), true) = (&graph, sco_up) {
                new_audio = CallAudio::Pc;
                let (since, reported, asked_phone) = {
                    let mut st = lock(&dev.calls);
                    let since = *st.sco_since.get_or_insert_with(Instant::now);
                    (since, st.links_reported, st.asked_phone)
                };
                if let Some(ec) = echo.as_mut() {
                    // The canceller owns the routing now; do not add links
                    // to the raw devices next to it.
                    echo_target(g, &mac, ec).await;
                } else if since.elapsed() >= LINK_GRACE {
                    let r = routed.get_or_insert_with(|| Routed {
                        mac: mac.clone(),
                        card_id: g.bluez_card(&mac).map(|c| c.id).unwrap_or_default(),
                        ..Default::default()
                    });
                    let made = ensure_links(g, &mac, r).await;
                    if !reported && made == 0 {
                        let (heard, mic) = g.hfp_linked(&mac);
                        if heard && mic {
                            info!(
                                "call audio of {} on the PC, both directions linked",
                                &dev.id[..8]
                            );
                        } else {
                            warn!(
                                "call audio of {} on the PC but not fully linked (caller audible: {heard}, microphone sent: {mic}); default sink {:?}, default source {:?}",
                                &dev.id[..8],
                                g.default_sink,
                                g.default_source
                            );
                        }
                        lock(&dev.calls).links_reported = true;
                    }
                    // On the PC's own speakers and microphone the caller
                    // would hear themselves: put the echo canceller in.
                    if cfg.call_echo_cancel && made == 0 && g.plan_links(&mac).on_defaults {
                        match echo_start(g, &mac).await {
                            Ok(ec) => echo = Some(ec),
                            Err(e) => {
                                warn!("no echo cancellation for this call: {e:#}");
                                // Do not retry every second.
                                echo = Some(EchoCancel::default());
                            }
                        }
                    }
                }
                // PC audio is switched off (`CallAudioOnPc = false`) but the
                // phone picked us anyway: hand the call back once.
                if !want_pc && !asked_phone {
                    lock(&dev.calls).asked_phone = true;
                    if let Some(c) = &call {
                        if let Err(e) = self.request_route(dev, &c.id, pb::AudioRoute::Phone) {
                            debug!("ROUTE phone: {e}");
                        }
                    }
                }
            } else {
                // A new SCO link brings new nodes (ids may repeat).
                if let Some(ec) = echo.as_mut() {
                    ec.targeted.clear();
                }
                let asked = {
                    let mut st = lock(&dev.calls);
                    st.sco_since = None;
                    st.links_reported = false;
                    let asked = st.asked_pc;
                    st.asked_pc = asked || (connected && want_pc);
                    asked
                };
                if let (Some(g), true, false) = (&graph, connected && want_pc, asked) {
                    // Make sure the card can carry a call, then ask the phone
                    // to use us (Telecom usually does this by itself).
                    if let Some(card) = g.bluez_card(&mac) {
                        if let Some(p) = pipewire::choose_call_profile(card) {
                            info!(
                                "switching {} to profile {} ({})",
                                card.name, p.name, p.index
                            );
                            let prev = card.current_profile.as_ref().map(|c| c.index);
                            match set_profile(card.id, p.index).await {
                                Ok(()) => {
                                    routed = Some(Routed {
                                        mac: mac.clone(),
                                        card_id: card.id,
                                        prev_profile: prev,
                                        ..Default::default()
                                    });
                                }
                                Err(e) => warn!("cannot select the call profile: {e:#}"),
                            }
                        }
                    }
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
                }
            }
        }
        let changed = {
            let mut st = lock(&dev.calls);
            st.routed = routed;
            st.echo = echo;
            let changed = st.audio != new_audio;
            st.audio = new_audio;
            changed
        };
        if changed {
            info!("CallAudio of {} = {}", &dev.id[..8], new_audio.as_str());
            device_props_changed!(self, &dev.id, call_audio_changed, calls_changed);
        }
    }

    /// Keep [`Self::audio_update`] running while the device has calls: the
    /// phone (or the user on the phone) can move the audio at any time.
    pub fn audio_watch(&self, dev: &Arc<DeviceState>) {
        {
            let mut st = lock(&dev.calls);
            if st.audio_watch || !st.tracker.any_call() {
                return;
            }
            st.audio_watch = true;
        }
        let features = self.clone_arc();
        let dev = dev.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(WATCH_INTERVAL).await;
                features.audio_update(&dev).await;
                let mut st = lock(&dev.calls);
                if !st.tracker.any_call() {
                    st.audio_watch = false;
                    break;
                }
            }
        });
    }

    /// The phone refused a `ROUTE` we sent for the user. "Back to the phone"
    /// can still be done from here by closing the SCO link; the other
    /// targets need the phone.
    pub async fn route_refused(
        &self,
        dev: &Arc<DeviceState>,
        request_id: &str,
        route: pb::AudioRoute,
        error: &str,
    ) {
        let mac = lock(&dev.calls).bt_address.clone();
        let reason = match (route, error) {
            (pb::AudioRoute::Phone, _) => {
                let res = {
                    let _serial = dev.audio_lock.lock().await;
                    drop_sco(&mac).await
                };
                match res {
                    Ok(()) => {
                        self.audio_update(dev).await;
                        return;
                    }
                    Err(e) => format!("could not move the call audio to the phone: {e:#}"),
                }
            }
            (pb::AudioRoute::Speaker, "route_unsupported") => {
                "this phone only switches to its loudspeaker from its own call screen".to_string()
            }
            (_, "route_unsupported") => {
                "this phone only switches the call audio to the PC from its own call screen (choose this PC under Bluetooth there)".to_string()
            }
            (_, "route_unavailable") => {
                "the phone does not offer that audio output right now".to_string()
            }
            (_, e) => e.to_string(),
        };
        // The choice did not take effect: fall back to the configured default.
        lock(&dev.calls).audio_override = None;
        device_signal!(
            self,
            &dev.id,
            call_command_failed(request_id.to_string(), reason)
        );
        self.audio_update(dev).await;
    }
}
