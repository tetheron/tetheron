// SPDX-License-Identifier: GPL-3.0-or-later
//! Typed forms of the Milestone 3 (calls) D-Bus surface from
//! `docs/reference/dbus-api.md` "Milestone 3 additions (calls)" plus the pure helpers
//! the UI needs around them (call-log merging, timer formatting, capability
//! gating). Everything here is GTK-free so it can be unit tested.

use std::cmp::Ordering;
use std::collections::HashMap;

use super::DeviceSnapshot;

/// `status` field of a call dict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum CallStatus {
    #[default]
    Ringing,
    Dialing,
    Active,
    Holding,
    Ended,
}

impl CallStatus {
    pub const ALL: [Self; 5] = [
        Self::Ringing,
        Self::Dialing,
        Self::Active,
        Self::Holding,
        Self::Ended,
    ];

    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "dialing" | "connecting" => Self::Dialing,
            "active" => Self::Active,
            "holding" | "held" => Self::Holding,
            "ended" | "disconnected" | "idle" => Self::Ended,
            _ => Self::Ringing,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ringing => "ringing",
            Self::Dialing => "dialing",
            Self::Active => "active",
            Self::Holding => "holding",
            Self::Ended => "ended",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ringing => "Incoming call",
            Self::Dialing => "Calling…",
            Self::Active => "On call",
            Self::Holding => "On hold",
            Self::Ended => "Call ended",
        }
    }

    /// The call still exists on the phone (anything but `ended`).
    pub fn is_live(self) -> bool {
        !matches!(self, Self::Ended)
    }
}

/// `direction` field of a call dict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum CallDirection {
    #[default]
    Incoming,
    Outgoing,
}

impl CallDirection {
    pub fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("outgoing") {
            Self::Outgoing
        } else {
            Self::Incoming
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Incoming => "incoming",
            Self::Outgoing => "outgoing",
        }
    }
}

/// `route` field of a call dict: where the phone sends the audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum CallRoute {
    #[default]
    Phone,
    Speaker,
    Bluetooth,
}

impl CallRoute {
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "speaker" => Self::Speaker,
            "bluetooth" | "bt" => Self::Bluetooth,
            _ => Self::Phone,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Phone => "phone",
            Self::Speaker => "speaker",
            Self::Bluetooth => "bluetooth",
        }
    }
}

/// Call dict (`Calls` property, `CallStateChanged`, `IncomingCall`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Call {
    pub id: String,
    pub number: String,
    pub display_name: String,
    pub photo_path: String,
    pub status: CallStatus,
    pub direction: CallDirection,
    pub start_ms: u64,
    /// When the call became active (0 while ringing/dialing).
    pub connected_ms: u64,
    pub sub_id: i32,
    pub muted: bool,
    pub route: CallRoute,
    pub audio_on_pc: bool,
}

impl Call {
    /// Contact name, else the number, else "Unknown caller".
    pub fn title(&self) -> String {
        if !self.display_name.trim().is_empty() {
            self.display_name.clone()
        } else if !self.number.trim().is_empty() {
            self.number.clone()
        } else {
            "Unknown caller".to_owned()
        }
    }

    /// The number when it is not already the title.
    pub fn subtitle(&self) -> String {
        if self.display_name.trim().is_empty() {
            String::new()
        } else {
            self.number.clone()
        }
    }

    /// Milliseconds since the call connected (0 when not connected yet).
    pub fn elapsed_ms(&self, now_ms: u64) -> u64 {
        if self.connected_ms == 0 {
            0
        } else {
            now_ms.saturating_sub(self.connected_ms)
        }
    }

    /// The audio target the UI should show as selected.
    pub fn audio_target(&self) -> AudioTarget {
        if self.audio_on_pc || self.route == CallRoute::Bluetooth {
            AudioTarget::Pc
        } else if self.route == CallRoute::Speaker {
            AudioTarget::Speaker
        } else {
            AudioTarget::Phone
        }
    }
}

/// The call the in-call window focuses on: active, else dialing, else
/// ringing, else holding.
pub fn primary_call(calls: &[Call]) -> Option<&Call> {
    [
        CallStatus::Active,
        CallStatus::Dialing,
        CallStatus::Ringing,
        CallStatus::Holding,
    ]
    .iter()
    .find_map(|s| calls.iter().find(|c| c.status == *s))
}

/// Calls that are connected or being connected (what the in-call window shows).
pub fn in_call(calls: &[Call]) -> bool {
    calls.iter().any(|c| {
        matches!(
            c.status,
            CallStatus::Active | CallStatus::Dialing | CallStatus::Holding
        )
    })
}

/// The first ringing call, if any.
pub fn ringing_call(calls: &[Call]) -> Option<&Call> {
    calls.iter().find(|c| c.status == CallStatus::Ringing)
}

/// `target` argument of `SetCallAudio`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum AudioTarget {
    Pc,
    #[default]
    Phone,
    Speaker,
}

impl AudioTarget {
    pub const ALL: [Self; 3] = [Self::Pc, Self::Phone, Self::Speaker];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pc => "pc",
            Self::Phone => "phone",
            Self::Speaker => "speaker",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pc => "PC",
            Self::Phone => "Phone",
            Self::Speaker => "Speaker",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Pc => "computer-symbolic",
            Self::Phone => "phone-symbolic",
            Self::Speaker => "audio-speakers-symbolic",
        }
    }
}

/// `BtState` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum BtState {
    /// No adapter / BlueZ (also the value when the daemon predates M3).
    #[default]
    Unavailable,
    Off,
    Unpaired,
    Paired,
    Connected,
}

impl BtState {
    pub const ALL: [Self; 5] = [
        Self::Unavailable,
        Self::Off,
        Self::Unpaired,
        Self::Paired,
        Self::Connected,
    ];

    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "off" => Self::Off,
            "unpaired" => Self::Unpaired,
            "paired" => Self::Paired,
            "connected" => Self::Connected,
            _ => Self::Unavailable,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::Off => "off",
            Self::Unpaired => "unpaired",
            Self::Paired => "paired",
            Self::Connected => "connected",
        }
    }

    /// Row title for the Bluetooth status row.
    pub fn title(self) -> &'static str {
        match self {
            Self::Unavailable => "Bluetooth not available",
            Self::Off => "Bluetooth is off",
            Self::Unpaired => "Call audio not set up",
            Self::Paired => "Call audio disconnected",
            Self::Connected => "Call audio through this PC",
        }
    }

    /// Explanation for the Bluetooth status row.
    pub fn description(self) -> &'static str {
        match self {
            Self::Unavailable => {
                "No Bluetooth adapter found (or BlueZ is not running). Calls can still be controlled here; audio stays on the phone."
            }
            Self::Off => {
                "Turn on Bluetooth on this PC to talk through it. Answering and dialing work without it."
            }
            Self::Unpaired => {
                "Pair the phone over Bluetooth once to talk through this PC during calls."
            }
            Self::Paired => {
                "Paired, but the hands-free link is down. Connect to take calls on this PC."
            }
            Self::Connected => {
                "This PC is the phone's hands-free device; answered calls can play here."
            }
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Unavailable | Self::Off => "bluetooth-disabled-symbolic",
            Self::Unpaired | Self::Paired => "bluetooth-symbolic",
            Self::Connected => "bluetooth-active-symbolic",
        }
    }

    pub fn is_connected(self) -> bool {
        self == Self::Connected
    }
}

/// `CallAudio` property: where call audio currently plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum CallAudio {
    Phone,
    Pc,
    #[default]
    None,
}

impl CallAudio {
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "phone" => Self::Phone,
            "pc" => Self::Pc,
            _ => Self::None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Phone => "phone",
            Self::Pc => "pc",
            Self::None => "none",
        }
    }
}

/// `type` field of a call-log dict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum CallLogType {
    #[default]
    Incoming,
    Outgoing,
    Missed,
    Rejected,
    Blocked,
    Voicemail,
}

impl CallLogType {
    pub const ALL: [Self; 6] = [
        Self::Incoming,
        Self::Outgoing,
        Self::Missed,
        Self::Rejected,
        Self::Blocked,
        Self::Voicemail,
    ];

    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "outgoing" => Self::Outgoing,
            "missed" => Self::Missed,
            "rejected" | "declined" => Self::Rejected,
            "blocked" => Self::Blocked,
            "voicemail" => Self::Voicemail,
            _ => Self::Incoming,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Incoming => "incoming",
            Self::Outgoing => "outgoing",
            Self::Missed => "missed",
            Self::Rejected => "rejected",
            Self::Blocked => "blocked",
            Self::Voicemail => "voicemail",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Incoming => "Incoming",
            Self::Outgoing => "Outgoing",
            Self::Missed => "Missed",
            Self::Rejected => "Declined",
            Self::Blocked => "Blocked",
            Self::Voicemail => "Voicemail",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Incoming => "call-incoming-symbolic",
            Self::Outgoing => "call-outgoing-symbolic",
            Self::Missed => "call-missed-symbolic",
            Self::Rejected => "call-stop-symbolic",
            Self::Blocked => "action-unavailable-symbolic",
            Self::Voicemail => "media-tape-symbolic",
        }
    }

    /// Shown in red in the call log.
    pub fn is_missed(self) -> bool {
        self == Self::Missed
    }
}

/// Call-log dict (`GetCallLog`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CallLogEntry {
    pub id: String,
    pub number: String,
    /// Contact name, falls back to the log's cached name.
    pub name: String,
    pub photo_path: String,
    pub kind: CallLogType,
    pub date_ms: u64,
    pub duration_s: u32,
    pub sub_id: i32,
    /// Unseen missed call.
    pub new: bool,
}

impl CallLogEntry {
    pub fn title(&self) -> String {
        if !self.name.trim().is_empty() {
            self.name.clone()
        } else if !self.number.trim().is_empty() {
            self.number.clone()
        } else {
            "Unknown number".to_owned()
        }
    }
}

/// Newest first; ties broken by id so the order is total and stable.
fn log_order(a: &CallLogEntry, b: &CallLogEntry) -> Ordering {
    b.date_ms.cmp(&a.date_ms).then_with(|| b.id.cmp(&a.id))
}

/// Merge a `GetCallLog` page into the list the UI holds: entries are
/// de-duplicated by `id` (a later copy replaces the earlier one, since
/// `before_ms` is inclusive and pages overlap at the boundary), and the
/// result is sorted newest first. Returns how many ids were new.
pub fn merge_call_log(existing: &mut Vec<CallLogEntry>, page: Vec<CallLogEntry>) -> usize {
    let mut index: HashMap<String, usize> = existing
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), i))
        .collect();
    let mut added = 0;
    for entry in page {
        if entry.id.is_empty() {
            continue;
        }
        match index.get(&entry.id) {
            Some(&i) => existing[i] = entry,
            None => {
                index.insert(entry.id.clone(), existing.len());
                existing.push(entry);
                added += 1;
            }
        }
    }
    existing.sort_by(log_order);
    added
}

/// The `before_ms` to ask for the next (older) page: the oldest date held.
pub fn next_page_before(entries: &[CallLogEntry]) -> u64 {
    entries.iter().map(|e| e.date_ms).min().unwrap_or(0)
}

/// In-call timer: "0:05", "12:34", "1:02:03".
pub fn format_call_timer(elapsed_ms: u64) -> String {
    let total = elapsed_ms / 1000;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Call-log duration: "45 s", "3 min 05 s", "1 h 02 min"; empty for 0.
pub fn format_call_duration(duration_s: u32) -> String {
    let (h, m, s) = (duration_s / 3600, duration_s / 60 % 60, duration_s % 60);
    match (h, m) {
        (0, 0) if s == 0 => String::new(),
        (0, 0) => format!("{s} s"),
        (0, _) => format!("{m} min {s:02} s"),
        _ => format!("{h} h {m:02} min"),
    }
}

/// Which parts of the call UI a device supports (capability gating).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CallCaps {
    /// `calls`: show call state, banner, in-call window, Calls tab.
    pub calls: bool,
    /// `calls.dial`: dialer.
    pub dial: bool,
    /// `calllog`: call log list.
    pub log: bool,
    /// `bluetooth`: Bluetooth call-audio setup.
    pub bluetooth: bool,
}

impl CallCaps {
    /// Gate on the peer's advertised capabilities (paired devices only).
    pub fn of(d: &DeviceSnapshot) -> Self {
        if !d.paired {
            return Self::default();
        }
        let calls = d.has_capability("calls");
        Self {
            calls,
            dial: calls && d.has_capability("calls.dial"),
            log: calls && d.has_capability("calllog"),
            bluetooth: calls && d.has_capability("bluetooth"),
        }
    }

    /// Show the Calls tab at all.
    pub fn tab(self) -> bool {
        self.calls && (self.dial || self.log || self.bluetooth)
    }
}

/// Stage of a `BluetoothPairing` signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum BtPairingStage {
    #[default]
    Powering,
    Discovering,
    Pairing,
    Confirm,
    Connecting,
    Done,
    Failed,
}

impl BtPairingStage {
    pub const ALL: [Self; 7] = [
        Self::Powering,
        Self::Discovering,
        Self::Pairing,
        Self::Confirm,
        Self::Connecting,
        Self::Done,
        Self::Failed,
    ];

    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "discovering" => Self::Discovering,
            "pairing" => Self::Pairing,
            "confirm" => Self::Confirm,
            "connecting" => Self::Connecting,
            "done" => Self::Done,
            "failed" | "error" => Self::Failed,
            _ => Self::Powering,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Powering => "powering",
            Self::Discovering => "discovering",
            Self::Pairing => "pairing",
            Self::Confirm => "confirm",
            Self::Connecting => "connecting",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Powering => "Turning on Bluetooth…",
            Self::Discovering => "Looking for your phone…",
            Self::Pairing => "Pairing…",
            Self::Confirm => "Confirm the code",
            Self::Connecting => "Connecting call audio…",
            Self::Done => "Call audio is set up",
            Self::Failed => "Pairing failed",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Powering => "Powering on this PC's Bluetooth adapter.",
            Self::Discovering => {
                "Keep Bluetooth on and the phone unlocked; Tether is looking for it nearby."
            }
            Self::Pairing => "Asking the phone to pair. Watch for a prompt on the phone.",
            Self::Confirm => "Confirm the same code on your phone.",
            Self::Connecting => "Connecting the hands-free link so calls can play on this PC.",
            Self::Done => {
                "Calls you answer on this PC will play through its speakers and microphone."
            }
            Self::Failed => "Make sure Bluetooth is on on both devices and try again.",
        }
    }

    /// The flow is still running.
    pub fn in_progress(self) -> bool {
        !matches!(self, Self::Done | Self::Failed | Self::Confirm)
    }

    /// Position on a 0..=4 progress scale (for the step indicator).
    pub fn step(self) -> u32 {
        match self {
            Self::Powering => 0,
            Self::Discovering => 1,
            Self::Pairing | Self::Confirm => 2,
            Self::Connecting => 3,
            Self::Done | Self::Failed => 4,
        }
    }
}

/// "SIM 1 · Telia" for a call's `sub_id`, only when the phone has several SIMs.
pub fn sim_label(sims: &[super::SimInfo], sub_id: i32) -> String {
    if sims.len() < 2 {
        return String::new();
    }
    match sims.iter().position(|s| s.sub_id == sub_id) {
        Some(i) => {
            let carrier = &sims[i].carrier;
            if carrier.is_empty() {
                format!("SIM {}", i + 1)
            } else {
                format!("SIM {} · {carrier}", i + 1)
            }
        }
        None => String::new(),
    }
}

/// Characters a dial string may contain.
pub fn is_dialable(number: &str) -> bool {
    let trimmed = number.trim();
    !trimmed.is_empty()
        && trimmed.chars().any(|c| c.is_ascii_digit())
        && trimmed
            .chars()
            .all(|c| c.is_ascii_digit() || " +-().*#,;pPwW".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::SimInfo;

    fn entry(id: &str, date: u64) -> CallLogEntry {
        CallLogEntry {
            id: id.into(),
            date_ms: date,
            ..Default::default()
        }
    }

    #[test]
    fn enums_round_trip() {
        for s in CallStatus::ALL {
            assert_eq!(CallStatus::parse(s.as_str()), s);
        }
        for s in BtState::ALL {
            assert_eq!(BtState::parse(s.as_str()), s);
        }
        for t in CallLogType::ALL {
            assert_eq!(CallLogType::parse(t.as_str()), t);
        }
        for s in BtPairingStage::ALL {
            assert_eq!(BtPairingStage::parse(s.as_str()), s);
        }
        for r in [CallRoute::Phone, CallRoute::Speaker, CallRoute::Bluetooth] {
            assert_eq!(CallRoute::parse(r.as_str()), r);
        }
        for a in [CallAudio::Phone, CallAudio::Pc, CallAudio::None] {
            assert_eq!(CallAudio::parse(a.as_str()), a);
        }
        assert_eq!(BtState::parse("garbage"), BtState::Unavailable);
        assert_eq!(CallDirection::parse("OUTGOING"), CallDirection::Outgoing);
        assert!(CallLogType::Missed.is_missed());
        assert!(!CallLogType::Rejected.is_missed());
        assert!(!CallStatus::Ended.is_live());
    }

    #[test]
    fn merge_dedupes_and_sorts() {
        let mut list = vec![entry("a", 300), entry("b", 200)];
        // Overlapping page (inclusive before_ms): "b" again plus two older.
        let added = merge_call_log(
            &mut list,
            vec![entry("b", 200), entry("c", 100), entry("d", 200)],
        );
        assert_eq!(added, 2);
        let ids: Vec<&str> = list.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["a", "d", "b", "c"]);
        // A newer page replaces changed entries (e.g. `new` cleared).
        let mut seen = entry("a", 300);
        seen.new = true;
        assert_eq!(merge_call_log(&mut list, vec![seen.clone()]), 0);
        assert!(list[0].new);
        // Empty ids are ignored.
        assert_eq!(merge_call_log(&mut list, vec![entry("", 999)]), 0);
        assert_eq!(list.len(), 4);
        assert_eq!(next_page_before(&list), 100);
        assert_eq!(next_page_before(&[]), 0);
    }

    #[test]
    fn timers_and_durations() {
        assert_eq!(format_call_timer(0), "0:00");
        assert_eq!(format_call_timer(5_400), "0:05");
        assert_eq!(format_call_timer(754_000), "12:34");
        assert_eq!(format_call_timer(3_723_000), "1:02:03");
        assert_eq!(format_call_duration(0), "");
        assert_eq!(format_call_duration(45), "45 s");
        assert_eq!(format_call_duration(185), "3 min 05 s");
        assert_eq!(format_call_duration(3_720), "1 h 02 min");
        let c = Call {
            connected_ms: 1_000,
            ..Default::default()
        };
        assert_eq!(c.elapsed_ms(61_000), 60_000);
        assert_eq!(c.elapsed_ms(500), 0);
        assert_eq!(Call::default().elapsed_ms(10_000), 0);
    }

    #[test]
    fn capability_gating() {
        let mut d = DeviceSnapshot {
            paired: true,
            capabilities: vec!["calls".into(), "calllog".into()],
            ..Default::default()
        };
        let caps = CallCaps::of(&d);
        assert!(caps.calls && caps.log && caps.tab());
        assert!(!caps.dial && !caps.bluetooth);
        d.capabilities.push("calls.dial".into());
        d.capabilities.push("bluetooth".into());
        assert!(CallCaps::of(&d).dial && CallCaps::of(&d).bluetooth);
        // Sub-capabilities without `calls` show nothing.
        d.capabilities.retain(|c| c != "calls");
        assert_eq!(CallCaps::of(&d), CallCaps::default());
        assert!(!CallCaps::of(&d).tab());
        // Unpaired devices show nothing.
        d.capabilities.push("calls".into());
        d.paired = false;
        assert_eq!(CallCaps::of(&d), CallCaps::default());
    }

    #[test]
    fn primary_call_prefers_active() {
        let mk = |id: &str, status| Call {
            id: id.into(),
            status,
            ..Default::default()
        };
        let calls = vec![
            mk("h", CallStatus::Holding),
            mk("r", CallStatus::Ringing),
            mk("a", CallStatus::Active),
        ];
        assert_eq!(primary_call(&calls).map(|c| c.id.as_str()), Some("a"));
        assert!(in_call(&calls));
        assert_eq!(ringing_call(&calls).map(|c| c.id.as_str()), Some("r"));
        assert!(!in_call(&[mk("r", CallStatus::Ringing)]));
        assert!(primary_call(&[]).is_none());
    }

    #[test]
    fn titles_targets_and_sims() {
        let mut c = Call {
            number: "+45 1234".into(),
            ..Default::default()
        };
        assert_eq!(c.title(), "+45 1234");
        assert_eq!(c.subtitle(), "");
        c.display_name = "Ada".into();
        assert_eq!(c.title(), "Ada");
        assert_eq!(c.subtitle(), "+45 1234");
        assert_eq!(c.audio_target(), AudioTarget::Phone);
        c.route = CallRoute::Speaker;
        assert_eq!(c.audio_target(), AudioTarget::Speaker);
        c.audio_on_pc = true;
        assert_eq!(c.audio_target(), AudioTarget::Pc);
        assert_eq!(Call::default().title(), "Unknown caller");

        let sims = vec![
            SimInfo {
                sub_id: 3,
                carrier: "Telia".into(),
                ..Default::default()
            },
            SimInfo {
                sub_id: 7,
                ..Default::default()
            },
        ];
        assert_eq!(sim_label(&sims, 3), "SIM 1 · Telia");
        assert_eq!(sim_label(&sims, 7), "SIM 2");
        assert_eq!(sim_label(&sims, 9), "");
        assert_eq!(sim_label(&sims[..1], 3), "");
        assert!(is_dialable("+45 (12) 34-56"));
        assert!(is_dialable("*#06#"));
        assert!(!is_dialable("hello"));
        assert!(!is_dialable("   "));
    }
}
