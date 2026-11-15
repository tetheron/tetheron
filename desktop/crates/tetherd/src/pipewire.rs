// SPDX-License-Identifier: GPL-3.0-or-later
//! Pure PipeWire graph logic for call audio (ADR-0015): parse `pw-dump`
//! JSON, find the phone's BlueZ card and its HFP nodes, pick the call
//! profile and plan the links between the phone's HFP nodes and the default
//! sink/source. No I/O here; [`crate::features::audio`] runs the tools.
//!
//! The PipeWire object model as dumped by `pw-dump` (a JSON array):
//! - `PipeWire:Interface:Device` with `info.props` (`device.api = "bluez5"`,
//!   `api.bluez5.address`) and `info.params.EnumProfile` / `Profile`
//!   (`{index, name, description, available}`);
//! - `PipeWire:Interface:Node` with `info.props` (`device.id`, `node.name`,
//!   `media.class`, `api.bluez5.profile`, `api.bluez5.codec`);
//! - `PipeWire:Interface:Port` with `info.direction` (`input`/`output`) and
//!   `info.props` (`node.id`, `port.name`, `audio.channel`, `port.monitor`);
//! - `PipeWire:Interface:Link` with `info.output-port-id` / `input-port-id`;
//! - `PipeWire:Interface:Metadata` named `default` with entries
//!   `default.audio.sink` / `default.audio.source` = `{"name": "<node.name>"}`.

use serde_json::Value;

/// Profile names that carry the HFP audio-gateway link when the *remote*
/// device is a phone (PipeWire is the hands-free unit), most preferred first.
/// PipeWire's bluez5 device names this profile `audio-gateway` ("Audio
/// Gateway (A2DP Source & HSP/HFP AG)"); `headset-head-unit` is what a
/// headset-style card exposes and is kept as a fallback.
pub const CALL_PROFILES: &[&str] = &["audio-gateway", "headset-head-unit"];

/// Codecs only used on SCO (HFP/HSP) transports.
const SCO_CODECS: &[&str] = &["cvsd", "msbc", "lc3_swb", "lc3-swb"];

/// A card profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub index: u32,
    pub name: String,
    pub available: bool,
}

/// A `PipeWire:Interface:Device`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: u32,
    pub name: String,
    pub api: String,
    pub bluez_address: String,
    pub profiles: Vec<Profile>,
    pub current_profile: Option<Profile>,
}

/// A `PipeWire:Interface:Node`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: u32,
    pub name: String,
    pub media_class: String,
    pub device_id: Option<u32>,
    pub bluez_address: String,
    pub bluez_profile: String,
    pub bluez_codec: String,
}

/// Port direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    In,
    Out,
}

/// A `PipeWire:Interface:Port`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    pub id: u32,
    pub node_id: u32,
    pub name: String,
    pub direction: Direction,
    pub channel: String,
    pub monitor: bool,
}

/// The parts of the graph call routing needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    pub devices: Vec<Device>,
    pub nodes: Vec<Node>,
    pub ports: Vec<Port>,
    /// `(output_port_id, input_port_id)` of existing links.
    pub links: Vec<(u32, u32)>,
    /// `node.name` of the default sink, if known.
    pub default_sink: Option<String>,
    /// `node.name` of the default source, if known.
    pub default_source: Option<String>,
}

/// The phone's HFP nodes. They exist only while the phone keeps the SCO
/// link open, so their presence means "call audio is on this PC".
///
/// With the phone as audio gateway PipeWire creates them as *streams*
/// (`Stream/Output/Audio` for the caller's voice, `Stream/Input/Audio` for
/// our microphone, both `media.role = Communication`), which WirePlumber
/// links to the default sink/source by itself. A headset-style card exposes
/// `Audio/Source` / `Audio/Sink` instead; both shapes are accepted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HfpNodes<'a> {
    /// Phone → PC voice.
    pub source: Option<&'a Node>,
    /// PC microphone → phone.
    pub sink: Option<&'a Node>,
}

impl HfpNodes<'_> {
    /// The SCO link is up.
    pub fn any(&self) -> bool {
        self.source.is_some() || self.sink.is_some()
    }
}

/// Links to create for a routed call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkPlan {
    /// `(output_port_id, input_port_id)` to create.
    pub create: Vec<(u32, u32)>,
    /// Wanted links that already exist (WirePlumber or a previous run made them).
    pub existing: Vec<(u32, u32)>,
    /// Both directions are fully linked to the default sink and source
    /// (the PC's own speakers and microphone rather than a headset).
    pub on_defaults: bool,
}

fn props(obj: &Value) -> Option<&serde_json::Map<String, Value>> {
    obj.pointer("/info/props")
        .and_then(Value::as_object)
        .or_else(|| obj.get("props").and_then(Value::as_object))
}

fn str_prop(p: &serde_json::Map<String, Value>, key: &str) -> String {
    match p.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn u32_prop(p: &serde_json::Map<String, Value>, key: &str) -> Option<u32> {
    match p.get(key)? {
        Value::Number(n) => n.as_u64().and_then(|v| u32::try_from(v).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn bool_prop(p: &serde_json::Map<String, Value>, key: &str) -> bool {
    match p.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "true" || s == "1",
        _ => false,
    }
}

fn parse_profile(v: &Value) -> Option<Profile> {
    let o = v.as_object()?;
    let index = u32_prop(o, "index")?;
    let name = str_prop(o, "name");
    let available = match o.get("available") {
        Some(Value::String(s)) => s != "no",
        Some(Value::Bool(b)) => *b,
        _ => true,
    };
    Some(Profile {
        index,
        name,
        available,
    })
}

/// Default-node name from a metadata value: either a JSON object
/// `{"name": ...}` or a string containing that JSON.
fn metadata_name(v: &Value) -> Option<String> {
    match v {
        Value::Object(o) => o.get("name").and_then(Value::as_str).map(str::to_string),
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(o)) => o.get("name").and_then(Value::as_str).map(str::to_string),
            _ => Some(s.clone()).filter(|s| !s.is_empty()),
        },
        _ => None,
    }
}

/// Normalise a Bluetooth address for comparison.
pub fn norm_mac(mac: &str) -> String {
    mac.trim().replace('_', ":").to_ascii_uppercase()
}

/// Parse `pw-dump` output.
pub fn parse_dump(json: &str) -> anyhow::Result<Graph> {
    // `pw-dump` prints a second array when the graph changes while it is
    // dumping; the first one is the complete snapshot.
    let root: Value = serde_json::Deserializer::from_str(json)
        .into_iter::<Value>()
        .next()
        .ok_or_else(|| anyhow::anyhow!("pw-dump printed nothing"))??;
    let arr = root
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("pw-dump output is not an array"))?;
    let mut g = Graph::default();
    for obj in arr {
        let Some(id) = obj
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
        else {
            continue;
        };
        let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "PipeWire:Interface:Device" => {
                let Some(p) = props(obj) else { continue };
                let params = obj.pointer("/info/params");
                let profiles = params
                    .and_then(|ps| ps.get("EnumProfile"))
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(parse_profile).collect())
                    .unwrap_or_default();
                let current_profile = params
                    .and_then(|ps| ps.get("Profile"))
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(parse_profile);
                g.devices.push(Device {
                    id,
                    name: str_prop(p, "device.name"),
                    api: str_prop(p, "device.api"),
                    bluez_address: norm_mac(&str_prop(p, "api.bluez5.address")),
                    profiles,
                    current_profile,
                });
            }
            "PipeWire:Interface:Node" => {
                let Some(p) = props(obj) else { continue };
                g.nodes.push(Node {
                    id,
                    name: str_prop(p, "node.name"),
                    media_class: str_prop(p, "media.class"),
                    device_id: u32_prop(p, "device.id"),
                    bluez_address: norm_mac(&str_prop(p, "api.bluez5.address")),
                    bluez_profile: str_prop(p, "api.bluez5.profile"),
                    bluez_codec: str_prop(p, "api.bluez5.codec"),
                });
            }
            "PipeWire:Interface:Port" => {
                let Some(p) = props(obj) else { continue };
                let Some(node_id) = u32_prop(p, "node.id") else {
                    continue;
                };
                let dir = obj
                    .pointer("/info/direction")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| str_prop(p, "port.direction"));
                let direction = match dir.as_str() {
                    "output" | "out" => Direction::Out,
                    "input" | "in" => Direction::In,
                    _ => continue,
                };
                g.ports.push(Port {
                    id,
                    node_id,
                    name: str_prop(p, "port.name"),
                    direction,
                    channel: str_prop(p, "audio.channel"),
                    monitor: bool_prop(p, "port.monitor"),
                });
            }
            "PipeWire:Interface:Link" => {
                let info = obj.get("info");
                let get = |k: &str| {
                    info.and_then(|i| i.get(k))
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok())
                };
                if let (Some(o), Some(i)) = (get("output-port-id"), get("input-port-id")) {
                    g.links.push((o, i));
                }
            }
            "PipeWire:Interface:Metadata" => {
                let name = props(obj).map(|p| str_prop(p, "metadata.name"));
                if name.as_deref() != Some("default") {
                    continue;
                }
                let Some(entries) = obj.get("metadata").and_then(Value::as_array) else {
                    continue;
                };
                let mut configured_sink = None;
                let mut configured_source = None;
                for e in entries {
                    let key = e.get("key").and_then(Value::as_str).unwrap_or("");
                    let Some(v) = e.get("value").and_then(metadata_name) else {
                        continue;
                    };
                    match key {
                        "default.audio.sink" => g.default_sink = Some(v),
                        "default.audio.source" => g.default_source = Some(v),
                        "default.configured.audio.sink" => configured_sink = Some(v),
                        "default.configured.audio.source" => configured_source = Some(v),
                        _ => {}
                    }
                }
                if g.default_sink.is_none() {
                    g.default_sink = configured_sink;
                }
                if g.default_source.is_none() {
                    g.default_source = configured_source;
                }
            }
            _ => {}
        }
    }
    Ok(g)
}

impl Node {
    /// A BlueZ SCO (HFP/HSP) node.
    pub fn is_hfp(&self) -> bool {
        self.bluez_profile.starts_with("headset")
            || SCO_CODECS.contains(&self.bluez_codec.to_ascii_lowercase().as_str())
    }
}

impl Node {
    /// Has output ports carrying audio into the graph (a source device or
    /// an output stream).
    fn produces_audio(&self) -> bool {
        self.media_class.starts_with("Audio/Source")
            || self.media_class.starts_with("Stream/Output/Audio")
    }

    /// Has input ports taking audio from the graph (a sink device or an
    /// input stream).
    fn consumes_audio(&self) -> bool {
        self.media_class.starts_with("Audio/Sink")
            || self.media_class.starts_with("Stream/Input/Audio")
    }
}

impl Graph {
    /// The BlueZ card of `mac`.
    pub fn bluez_card(&self, mac: &str) -> Option<&Device> {
        let mac = norm_mac(mac);
        if mac.is_empty() {
            return None;
        }
        self.devices
            .iter()
            .find(|d| d.api == "bluez5" && d.bluez_address == mac)
    }

    fn node_by_name(&self, name: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.name == name)
    }

    /// The phone's HFP source and sink nodes.
    pub fn hfp_nodes(&self, mac: &str) -> HfpNodes<'_> {
        let card = self.bluez_card(mac);
        let mac = norm_mac(mac);
        let mine = |n: &&Node| {
            n.is_hfp()
                && (card.is_some_and(|c| n.device_id == Some(c.id))
                    || (!mac.is_empty() && n.bluez_address == mac))
        };
        HfpNodes {
            source: self.nodes.iter().filter(mine).find(|n| n.produces_audio()),
            sink: self.nodes.iter().filter(mine).find(|n| n.consumes_audio()),
        }
    }

    /// Default sink node (never a node of the phone itself).
    pub fn default_sink(&self, mac: &str) -> Option<&Node> {
        let n = self.node_by_name(self.default_sink.as_deref()?)?;
        (!self.is_phone_node(n, mac)).then_some(n)
    }

    /// Default source node (never a node of the phone itself).
    pub fn default_source(&self, mac: &str) -> Option<&Node> {
        let n = self.node_by_name(self.default_source.as_deref()?)?;
        (!self.is_phone_node(n, mac)).then_some(n)
    }

    fn is_phone_node(&self, n: &Node, mac: &str) -> bool {
        let mac = norm_mac(mac);
        (!mac.is_empty() && n.bluez_address == mac)
            || self
                .bluez_card(&mac)
                .is_some_and(|c| n.device_id == Some(c.id))
    }

    fn ports_of(&self, node: u32, dir: Direction) -> Vec<&Port> {
        let mut v: Vec<&Port> = self
            .ports
            .iter()
            .filter(|p| p.node_id == node && p.direction == dir && !p.monitor)
            .collect();
        v.sort_by_key(|p| p.id);
        v
    }

    /// Existing links on the non-monitor `dir` ports of `node`.
    fn links_of(&self, node: u32, dir: Direction) -> Vec<(u32, u32)> {
        let ports = self.ports_of(node, dir);
        self.links
            .iter()
            .copied()
            .filter(|(o, i)| {
                ports.iter().any(|p| match dir {
                    Direction::Out => p.id == *o,
                    Direction::In => p.id == *i,
                })
            })
            .collect()
    }

    /// Links between the phone's HFP nodes and the default sink/source:
    /// phone source → default sink, default source → phone sink. Mono ports
    /// fan out to every channel of the other side; a mono input takes only
    /// the `MONO`/`FL`/first output (no double gain from summing L+R); other
    /// layouts are matched by channel name.
    ///
    /// A direction the session manager already linked somewhere else (for
    /// example to a headset the user picked for calls) is left alone and
    /// reported as existing.
    pub fn plan_links(&self, mac: &str) -> LinkPlan {
        let hfp = self.hfp_nodes(mac);
        let mut plan = LinkPlan::default();
        let mut complete = 0;
        let mut direction = |wanted: Vec<(u32, u32)>, present: Vec<(u32, u32)>| {
            if !wanted.is_empty() && wanted.iter().all(|l| present.contains(l)) {
                complete += 1;
            }
            if present.iter().any(|l| !wanted.contains(l)) {
                for l in present {
                    if !plan.existing.contains(&l) {
                        plan.existing.push(l);
                    }
                }
                return;
            }
            for l in wanted {
                let list = if present.contains(&l) {
                    &mut plan.existing
                } else {
                    &mut plan.create
                };
                if !list.contains(&l) {
                    list.push(l);
                }
            }
        };
        if let Some(src) = hfp.source {
            let wanted = self
                .default_sink(mac)
                .map(|sink| {
                    pair_ports(
                        &self.ports_of(src.id, Direction::Out),
                        &self.ports_of(sink.id, Direction::In),
                    )
                })
                .unwrap_or_default();
            direction(wanted, self.links_of(src.id, Direction::Out));
        }
        if let Some(sink) = hfp.sink {
            let wanted = self
                .default_source(mac)
                .map(|src| {
                    pair_ports(
                        &self.ports_of(src.id, Direction::Out),
                        &self.ports_of(sink.id, Direction::In),
                    )
                })
                .unwrap_or_default();
            direction(wanted, self.links_of(sink.id, Direction::In));
        }
        plan.on_defaults = complete == 2;
        plan
    }

    /// Whether a node called `name` exists.
    pub fn has_node(&self, name: &str) -> bool {
        self.node_by_name(name).is_some()
    }

    /// Whether each direction of the call audio is linked to something:
    /// `(caller's voice is played, our microphone reaches the phone)`.
    pub fn hfp_linked(&self, mac: &str) -> (bool, bool) {
        let hfp = self.hfp_nodes(mac);
        (
            hfp.source
                .is_some_and(|n| !self.links_of(n.id, Direction::Out).is_empty()),
            hfp.sink
                .is_some_and(|n| !self.links_of(n.id, Direction::In).is_empty()),
        )
    }
}

fn is_mono(ports: &[&Port]) -> bool {
    ports.len() == 1
        || ports
            .iter()
            .all(|p| p.channel == "MONO" || p.channel.is_empty())
}

fn pair_ports(outs: &[&Port], ins: &[&Port]) -> Vec<(u32, u32)> {
    if outs.is_empty() || ins.is_empty() {
        return Vec::new();
    }
    if outs.len() == 1 {
        return ins.iter().map(|i| (outs[0].id, i.id)).collect();
    }
    if ins.len() == 1 || is_mono(ins) {
        let pick = outs
            .iter()
            .find(|p| p.channel == "MONO")
            .or_else(|| outs.iter().find(|p| p.channel == "FL"))
            .unwrap_or(&outs[0]);
        return ins.iter().map(|i| (pick.id, i.id)).collect();
    }
    if is_mono(outs) {
        return ins.iter().map(|i| (outs[0].id, i.id)).collect();
    }
    let mut v = Vec::new();
    for i in ins {
        if let Some(o) = outs.iter().find(|o| o.channel == i.channel) {
            v.push((o.id, i.id));
        }
    }
    v
}

/// The call profile to select on `card`, if it offers one. Returns `None`
/// when the current profile already is a call profile.
pub fn choose_call_profile(card: &Device) -> Option<&Profile> {
    if card
        .current_profile
        .as_ref()
        .is_some_and(|p| CALL_PROFILES.contains(&p.name.as_str()))
    {
        return None;
    }
    CALL_PROFILES.iter().find_map(|want| {
        card.profiles
            .iter()
            .find(|p| p.name == *want && p.available)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const PHONE: &str = "AA:BB:CC:DD:EE:FF";

    /// A desktop with a stereo ALSA sink/source and the phone connected over
    /// Bluetooth in A2DP (media) mode: no SCO nodes yet.
    pub fn dump_a2dp() -> String {
        r#"[
  { "id": 0, "type": "PipeWire:Interface:Core", "info": { "name": "pipewire-0" } },
  { "id": 33, "type": "PipeWire:Interface:Metadata",
    "props": { "metadata.name": "default" },
    "metadata": [
      { "subject": 0, "key": "default.configured.audio.sink", "type": "Spa:String:JSON", "value": { "name": "alsa_output.pci-0000_00_1f.3.analog-stereo" } },
      { "subject": 0, "key": "default.audio.sink", "type": "Spa:String:JSON", "value": { "name": "alsa_output.pci-0000_00_1f.3.analog-stereo" } },
      { "subject": 0, "key": "default.audio.source", "type": "Spa:String:JSON", "value": { "name": "alsa_input.pci-0000_00_1f.3.analog-stereo" } }
    ] },
  { "id": 40, "type": "PipeWire:Interface:Node",
    "info": { "state": "running", "props": { "node.name": "alsa_output.pci-0000_00_1f.3.analog-stereo", "media.class": "Audio/Sink", "device.id": 39, "object.id": 40 } } },
  { "id": 41, "type": "PipeWire:Interface:Port", "info": { "direction": "input", "props": { "node.id": 40, "port.name": "playback_FL", "audio.channel": "FL", "port.direction": "in" } } },
  { "id": 42, "type": "PipeWire:Interface:Port", "info": { "direction": "input", "props": { "node.id": 40, "port.name": "playback_FR", "audio.channel": "FR", "port.direction": "in" } } },
  { "id": 43, "type": "PipeWire:Interface:Port", "info": { "direction": "output", "props": { "node.id": 40, "port.name": "monitor_FL", "audio.channel": "FL", "port.monitor": true } } },
  { "id": 44, "type": "PipeWire:Interface:Port", "info": { "direction": "output", "props": { "node.id": 40, "port.name": "monitor_FR", "audio.channel": "FR", "port.monitor": true } } },
  { "id": 45, "type": "PipeWire:Interface:Node",
    "info": { "props": { "node.name": "alsa_input.pci-0000_00_1f.3.analog-stereo", "media.class": "Audio/Source", "device.id": 39 } } },
  { "id": 46, "type": "PipeWire:Interface:Port", "info": { "direction": "output", "props": { "node.id": 45, "port.name": "capture_FL", "audio.channel": "FL" } } },
  { "id": 47, "type": "PipeWire:Interface:Port", "info": { "direction": "output", "props": { "node.id": 45, "port.name": "capture_FR", "audio.channel": "FR" } } },
  { "id": 52, "type": "PipeWire:Interface:Device",
    "info": {
      "props": { "device.api": "bluez5", "device.name": "bluez_card.AA_BB_CC_DD_EE_FF", "device.description": "Galaxy A55", "api.bluez5.address": "AA:BB:CC:DD:EE:FF", "media.class": "Audio/Device" },
      "params": {
        "EnumProfile": [
          { "index": 0, "name": "off", "description": "Off", "available": "yes" },
          { "index": 1, "name": "audio-gateway", "description": "Audio Gateway (A2DP Source & HSP/HFP AG)", "available": "yes" },
          { "index": 2, "name": "a2dp-source", "description": "A2DP Source", "available": "yes" }
        ],
        "Profile": [ { "index": 2, "name": "a2dp-source", "description": "A2DP Source", "available": "yes" } ]
      } } },
  { "id": 60, "type": "PipeWire:Interface:Node",
    "info": { "props": { "node.name": "bluez_input.AA_BB_CC_DD_EE_FF.2", "media.class": "Audio/Source", "device.id": 52, "api.bluez5.address": "AA:BB:CC:DD:EE:FF", "api.bluez5.profile": "a2dp-source", "api.bluez5.codec": "sbc" } } },
  { "id": 61, "type": "PipeWire:Interface:Port", "info": { "direction": "output", "props": { "node.id": 60, "port.name": "capture_FL", "audio.channel": "FL" } } },
  { "id": 62, "type": "PipeWire:Interface:Port", "info": { "direction": "output", "props": { "node.id": 60, "port.name": "capture_FR", "audio.channel": "FR" } } }
]"#
        .to_string()
    }

    /// Same desktop while the phone holds the SCO link open: the SCO stream
    /// nodes exist (as PipeWire 1.0 creates them for a phone), and the
    /// phone's voice is already linked to the left speaker channel.
    pub fn dump_hfp() -> String {
        r#"[
  { "id": 33, "type": "PipeWire:Interface:Metadata",
    "props": { "metadata.name": "default" },
    "metadata": [
      { "subject": 0, "key": "default.audio.sink", "type": "Spa:String:JSON", "value": "{\"name\":\"alsa_output.pci-0000_00_1f.3.analog-stereo\"}" },
      { "subject": 0, "key": "default.audio.source", "type": "Spa:String:JSON", "value": { "name": "alsa_input.pci-0000_00_1f.3.analog-stereo" } }
    ] },
  { "id": 40, "type": "PipeWire:Interface:Node",
    "info": { "props": { "node.name": "alsa_output.pci-0000_00_1f.3.analog-stereo", "media.class": "Audio/Sink", "device.id": 39 } } },
  { "id": 41, "type": "PipeWire:Interface:Port", "info": { "direction": "input", "props": { "node.id": 40, "port.name": "playback_FL", "audio.channel": "FL" } } },
  { "id": 42, "type": "PipeWire:Interface:Port", "info": { "direction": "input", "props": { "node.id": 40, "port.name": "playback_FR", "audio.channel": "FR" } } },
  { "id": 45, "type": "PipeWire:Interface:Node",
    "info": { "props": { "node.name": "alsa_input.pci-0000_00_1f.3.analog-stereo", "media.class": "Audio/Source", "device.id": 39 } } },
  { "id": 46, "type": "PipeWire:Interface:Port", "info": { "direction": "output", "props": { "node.id": 45, "port.name": "capture_FL", "audio.channel": "FL" } } },
  { "id": 47, "type": "PipeWire:Interface:Port", "info": { "direction": "output", "props": { "node.id": 45, "port.name": "capture_FR", "audio.channel": "FR" } } },
  { "id": 52, "type": "PipeWire:Interface:Device",
    "info": {
      "props": { "device.api": "bluez5", "device.name": "bluez_card.AA_BB_CC_DD_EE_FF", "api.bluez5.address": "aa:bb:cc:dd:ee:ff" },
      "params": {
        "EnumProfile": [
          { "index": 0, "name": "off", "available": "yes" },
          { "index": 1, "name": "audio-gateway", "available": "yes" }
        ],
        "Profile": [ { "index": 1, "name": "audio-gateway" } ]
      } } },
  { "id": 70, "type": "PipeWire:Interface:Node",
    "info": { "props": { "node.name": "bluez_input.AA_BB_CC_DD_EE_FF.0", "media.class": "Stream/Output/Audio", "media.role": "Communication", "device.id": 52, "api.bluez5.address": "AA:BB:CC:DD:EE:FF", "api.bluez5.profile": "headset-audio-gateway", "api.bluez5.codec": "msbc" } } },
  { "id": 71, "type": "PipeWire:Interface:Port", "info": { "direction": "output", "props": { "node.id": 70, "port.name": "output_MONO", "audio.channel": "MONO" } } },
  { "id": 72, "type": "PipeWire:Interface:Node",
    "info": { "props": { "node.name": "bluez_output.AA_BB_CC_DD_EE_FF.0", "media.class": "Stream/Input/Audio", "media.role": "Communication", "device.id": 52, "api.bluez5.address": "AA:BB:CC:DD:EE:FF", "api.bluez5.profile": "headset-audio-gateway", "api.bluez5.codec": "msbc" } } },
  { "id": 73, "type": "PipeWire:Interface:Port", "info": { "direction": "input", "props": { "node.id": 72, "port.name": "input_MONO", "audio.channel": "MONO" } } },
  { "id": 74, "type": "PipeWire:Interface:Port", "info": { "direction": "output", "props": { "node.id": 72, "port.name": "monitor_MONO", "audio.channel": "MONO", "port.monitor": true } } },
  { "id": 90, "type": "PipeWire:Interface:Link", "info": { "output-node-id": 70, "output-port-id": 71, "input-node-id": 40, "input-port-id": 41, "state": "active" } }
]"#
        .to_string()
    }

    #[test]
    fn parses_objects_and_defaults() {
        let g = parse_dump(&dump_a2dp()).unwrap();
        assert_eq!(g.devices.len(), 1);
        assert_eq!(g.nodes.len(), 3);
        assert_eq!(g.ports.len(), 8);
        assert_eq!(
            g.default_sink.as_deref(),
            Some("alsa_output.pci-0000_00_1f.3.analog-stereo")
        );
        assert_eq!(
            g.default_source.as_deref(),
            Some("alsa_input.pci-0000_00_1f.3.analog-stereo")
        );
        let card = g.bluez_card("aa:bb:cc:dd:ee:ff").expect("card by mac");
        assert_eq!(card.id, 52);
        assert_eq!(card.profiles.len(), 3);
        assert_eq!(card.current_profile.as_ref().unwrap().name, "a2dp-source");
        assert!(g.bluez_card("11:22:33:44:55:66").is_none());
        assert!(g.bluez_card("").is_none());
    }

    #[test]
    fn profile_choice() {
        let g = parse_dump(&dump_a2dp()).unwrap();
        let card = g.bluez_card(PHONE).unwrap();
        assert_eq!(choose_call_profile(card).map(|p| p.index), Some(1));
        // Already on the call profile: nothing to do.
        let g = parse_dump(&dump_hfp()).unwrap();
        assert_eq!(choose_call_profile(g.bluez_card(PHONE).unwrap()), None);
        // Headset-style card: falls back to headset-head-unit.
        let mut card = card.clone();
        card.profiles = vec![
            Profile {
                index: 0,
                name: "off".into(),
                available: true,
            },
            Profile {
                index: 3,
                name: "headset-head-unit".into(),
                available: true,
            },
        ];
        assert_eq!(choose_call_profile(&card).map(|p| p.index), Some(3));
        card.profiles[1].available = false;
        assert_eq!(choose_call_profile(&card), None);
    }

    #[test]
    fn no_hfp_nodes_in_a2dp_mode() {
        let g = parse_dump(&dump_a2dp()).unwrap();
        let h = g.hfp_nodes(PHONE);
        assert!(h.source.is_none() && h.sink.is_none());
        assert_eq!(g.plan_links(PHONE), LinkPlan::default());
    }

    #[test]
    fn link_plan_skips_existing_and_monitors() {
        let g = parse_dump(&dump_hfp()).unwrap();
        let h = g.hfp_nodes(PHONE);
        assert_eq!(h.source.map(|n| n.id), Some(70));
        assert_eq!(h.sink.map(|n| n.id), Some(72));
        assert_eq!(g.default_sink(PHONE).map(|n| n.id), Some(40));
        let plan = g.plan_links(PHONE);
        // Mono phone voice fans out to both speaker channels; FL exists already.
        assert_eq!(plan.existing, vec![(71, 41)]);
        // Desktop mic: only FL goes into the mono phone input.
        assert_eq!(plan.create, vec![(71, 42), (46, 73)]);
    }

    #[test]
    fn default_never_points_at_the_phone() {
        let mut g = parse_dump(&dump_hfp()).unwrap();
        g.default_sink = Some("bluez_output.AA_BB_CC_DD_EE_FF.0".into());
        assert!(g.default_sink(PHONE).is_none());
        let plan = g.plan_links(PHONE);
        assert_eq!(plan.create, vec![(46, 73)]);
    }

    #[test]
    fn leaves_directions_linked_elsewhere_alone() {
        let mut g = parse_dump(&dump_hfp()).unwrap();
        assert_eq!(g.hfp_linked(PHONE), (true, false));
        // The session manager sent our microphone side to another source
        // (port 99, e.g. a headset): do not add the built-in mic on top.
        g.links.push((99, 73));
        assert_eq!(g.hfp_linked(PHONE), (true, true));
        let plan = g.plan_links(PHONE);
        assert_eq!(plan.create, vec![(71, 42)]);
        assert_eq!(plan.existing, vec![(71, 41), (99, 73)]);
    }

    #[test]
    fn knows_when_the_call_uses_the_default_devices() {
        let mut g = parse_dump(&dump_hfp()).unwrap();
        assert!(!g.plan_links(PHONE).on_defaults);
        g.links.extend([(71, 42), (46, 73)]);
        let plan = g.plan_links(PHONE);
        assert!(plan.create.is_empty() && plan.on_defaults);
        // Microphone side moved to another source: not the default devices.
        g.links.retain(|l| *l != (46, 73));
        g.links.push((99, 73));
        assert!(!g.plan_links(PHONE).on_defaults);
    }

    #[test]
    fn headset_style_nodes_are_accepted_too() {
        let json = dump_hfp()
            .replace("Stream/Output/Audio", "Audio/Source")
            .replace("Stream/Input/Audio", "Audio/Sink");
        let g = parse_dump(&json).unwrap();
        let h = g.hfp_nodes(PHONE);
        assert!(h.any());
        assert_eq!(h.source.map(|n| n.id), Some(70));
        assert_eq!(h.sink.map(|n| n.id), Some(72));
    }

    #[test]
    fn channel_matching() {
        let p = |id, ch: &str, dir| Port {
            id,
            node_id: 1,
            name: String::new(),
            direction: dir,
            channel: ch.into(),
            monitor: false,
        };
        let outs = [p(1, "FL", Direction::Out), p(2, "FR", Direction::Out)];
        let ins = [p(3, "FR", Direction::In), p(4, "FL", Direction::In)];
        let o: Vec<&Port> = outs.iter().collect();
        let i: Vec<&Port> = ins.iter().collect();
        assert_eq!(pair_ports(&o, &i), vec![(2, 3), (1, 4)]);
        assert!(pair_ports(&[], &i).is_empty());
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_dump("{}").is_err());
        assert!(parse_dump("not json").is_err());
        assert_eq!(parse_dump("[]").unwrap(), Graph::default());
        // A change during the dump appends another array.
        let twice = format!("{}\n[]\n", dump_hfp());
        assert_eq!(
            parse_dump(&twice).unwrap(),
            parse_dump(&dump_hfp()).unwrap()
        );
    }
}
