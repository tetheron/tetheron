// SPDX-License-Identifier: GPL-3.0-or-later
//! Typed forms of the Milestone 3 (calls) D-Bus surface from
//! `docs/reference/dbus-api.md` "Milestone 3 additions (calls)" plus the pure helpers
//! the UI needs around them (call-log merging, timer formatting, capability
//! gating). Everything here is GTK-free so it can be unit tested.

use std::cmp::Ordering;
use std::collections::HashMap;

use super::DeviceSnapshot;
use crate::i18n::{gettext, gettext_f, pgettext};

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

    pub fn label(self) -> String {
        match self {
            Self::Ringing => gettext("Incoming call"),
            Self::Dialing => gettext("Calling…"),
            Self::Active => gettext("On call"),
            Self::Holding => gettext("On hold"),
            Self::Ended => gettext("Call ended"),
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
            gettext("Unknown caller")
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

    pub fn label(self) -> String {
        match self {
            // Translators: where the sound of a phone call plays: this
            // computer, the phone's earpiece, or the phone's loudspeaker.
            Self::Pc => pgettext("call audio", "PC"),
            Self::Phone => pgettext("call audio", "Phone"),
            Self::Speaker => pgettext("call audio", "Speaker"),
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
    pub fn title(self) -> String {
        match self {
            Self::Unavailable => gettext("Bluetooth not available"),
            Self::Off => gettext("Bluetooth is off"),
            Self::Unpaired => gettext("Call audio not set up"),
            Self::Paired => gettext("Call audio disconnected"),
            Self::Connected => gettext("Call audio through this PC"),
        }
    }

    /// Explanation for the Bluetooth status row.
    pub fn description(self) -> String {
        match self {
            Self::Unavailable => gettext(
                "No Bluetooth adapter found (or BlueZ is not running). Calls can still be controlled here; audio stays on the phone.",
            ),
            Self::Off => gettext(
                "Turn on Bluetooth on this PC to talk through it. Answering and dialing work without it.",
            ),
            Self::Unpaired => gettext(
                "Pair the phone over Bluetooth once to talk through this PC during calls.",
            ),
            Self::Paired => gettext(
                "Paired, but the hands-free link is down. Connect to take calls on this PC.",
            ),
            Self::Connected => gettext(
                "This PC is the phone's hands-free device; answered calls can play here.",
            ),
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

    pub fn label(self) -> String {
        match self {
            // Translators: the kind of one call in the call history.
            Self::Incoming => pgettext("call log entry", "Incoming"),
            Self::Outgoing => pgettext("call log entry", "Outgoing"),
            Self::Missed => pgettext("call log entry", "Missed"),
            Self::Rejected => pgettext("call log entry", "Declined"),
            Self::Blocked => pgettext("call log entry", "Blocked"),
            Self::Voicemail => pgettext("call log entry", "Voicemail"),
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
            gettext("Unknown number")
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
        // Translators: how long a call lasted, in seconds.
        (0, 0) => gettext_f("{s} s", &[("s", &s)]),
        (0, _) => {
            let s = format!("{s:02}");
            // Translators: how long a call lasted, in minutes and seconds
            // ("3 min 05 s").
            gettext_f("{m} min {s} s", &[("m", &m), ("s", &s)])
        }
        _ => {
            let m = format!("{m:02}");
            // Translators: how long a call lasted, in hours and minutes
            // ("1 h 02 min").
            gettext_f("{h} h {m} min", &[("h", &h), ("m", &m)])
        }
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

    pub fn title(self) -> String {
        match self {
            Self::Powering => gettext("Turning on Bluetooth…"),
            Self::Discovering => gettext("Looking for your phone…"),
            Self::Pairing => gettext("Pairing…"),
            Self::Confirm => gettext("Confirm the code"),
            Self::Connecting => gettext("Connecting call audio…"),
            Self::Done => gettext("Call audio is set up"),
            Self::Failed => gettext("Pairing failed"),
        }
    }

    pub fn description(self) -> String {
        match self {
            Self::Powering => gettext("Powering on this PC's Bluetooth adapter."),
            Self::Discovering => gettext(
                "Keep Bluetooth on and the phone unlocked; Tetheron is looking for it nearby.",
            ),
            Self::Pairing => gettext("Asking the phone to pair. Watch for a prompt on the phone."),
            Self::Confirm => gettext("Confirm the same code on your phone."),
            Self::Connecting => {
                gettext("Connecting the hands-free link so calls can play on this PC.")
            }
            Self::Done => gettext(
                "Calls you answer on this PC will play through its speakers and microphone.",
            ),
            Self::Failed => gettext("Make sure Bluetooth is on on both devices and try again."),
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

/// A `sub_id` that means "no SIM chosen: the phone uses its default for
/// calls or messages". Only negative ids mean that; `0` is a real SIM.
pub const DEFAULT_SIM: i32 = -1;

/// What the phone says about the SIM of a `Dial`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialSimError {
    /// No SIM was given, the phone has several and no default for calls.
    ChooseSim,
    /// The SIM that was given is no longer in the phone.
    UnknownSim,
}

/// Reads a `Dial` failure. The call itself fails with the D-Bus error
/// `org.tether.Error.ChooseSim` or `org.tether.Error.UnknownSim` (the
/// backend keeps the name as the error text); `CallCommandFailed.error` is
/// exactly `choose_sim` or `unknown_sim`.
pub fn dial_sim_error(error: &str) -> Option<DialSimError> {
    let error = error.trim();
    if error == "choose_sim" || error.contains(CHOOSE_SIM_ERROR_NAME) {
        Some(DialSimError::ChooseSim)
    } else if error == "unknown_sim" || error.contains(UNKNOWN_SIM_ERROR_NAME) {
        Some(DialSimError::UnknownSim)
    } else {
        None
    }
}

/// D-Bus error names of `Dial` (`docs/reference/dbus-api.md`).
pub const CHOOSE_SIM_ERROR_NAME: &str = "org.tether.Error.ChooseSim";
pub const UNKNOWN_SIM_ERROR_NAME: &str = "org.tether.Error.UnknownSim";

/// The `sub_id` to send for a SIM picked earlier: itself while the phone has
/// that SIM (or reports no SIMs at all), else the phone's default.
pub fn usable_sub_id(sims: &[super::SimInfo], sub_id: i32) -> i32 {
    if sub_id < 0 || (!sims.is_empty() && !sims.iter().any(|s| s.sub_id == sub_id)) {
        DEFAULT_SIM
    } else {
        sub_id
    }
}

/// The number printed on a SIM in the UI: its slot when the phone reports
/// one, else its place in the list. Counted from 1.
fn sim_number(sims: &[super::SimInfo], index: usize) -> usize {
    sims[index].slot.map_or(index + 1, |s| s as usize + 1)
}

/// Short name of a SIM: the name the user gave it on the phone, else "SIM 1".
pub fn sim_short_name(sims: &[super::SimInfo], index: usize) -> String {
    let name = sims[index].display_name.trim();
    if name.is_empty() {
        let n = sim_number(sims, index);
        // Translators: a SIM card without a name, by its number: "SIM 1".
        gettext_f("SIM {n}", &[("n", &n)])
    } else {
        name.to_owned()
    }
}

/// Entry of a SIM picker: "Work · Lebara", or "SIM 2 · Lebara" when the
/// phone reports no name, or "SIM 2" when it reports no carrier either.
pub fn sim_choice_label(sims: &[super::SimInfo], index: usize) -> String {
    let short = sim_short_name(sims, index);
    let carrier = sims[index].carrier.trim();
    if carrier.is_empty() || carrier.eq_ignore_ascii_case(&short) {
        short
    } else {
        format!("{short} · {carrier}")
    }
}

/// "Work" or "SIM 1" for a call's or message's `sub_id`, only when the phone
/// has several SIMs and still has that one.
pub fn sim_short_label(sims: &[super::SimInfo], sub_id: i32) -> String {
    if sims.len() < 2 {
        return String::new();
    }
    sims.iter()
        .position(|s| s.sub_id == sub_id)
        .map(|i| sim_short_name(sims, i))
        .unwrap_or_default()
}

/// "SIM 1 · Telia" (or "Work · Telia") for a call's `sub_id`, only when the
/// phone has several SIMs.
pub fn sim_label(sims: &[super::SimInfo], sub_id: i32) -> String {
    if sims.len() < 2 {
        return String::new();
    }
    sims.iter()
        .position(|s| s.sub_id == sub_id)
        .map(|i| sim_choice_label(sims, i))
        .unwrap_or_default()
}

/// Do two dial strings mean the same subscriber? Digits only; a national
/// number matches its international form when at least seven digits agree.
pub fn same_number(a: &str, b: &str) -> bool {
    let digits = |s: &str| -> String { s.chars().filter(char::is_ascii_digit).collect() };
    let (a, b) = (digits(a), digits(b));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let (short, long) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    short == long || (short.len() >= 7 && long.ends_with(short.trim_start_matches('0')))
}

/// The SIM of the newest call-log entry with `number`, if the phone still
/// has that SIM. `entries` may be in any order.
pub fn sim_for_number(
    entries: &[CallLogEntry],
    number: &str,
    sims: &[super::SimInfo],
) -> Option<i32> {
    entries
        .iter()
        .filter(|e| same_number(&e.number, number))
        .filter(|e| sims.iter().any(|s| s.sub_id == e.sub_id))
        .max_by_key(|e| e.date_ms)
        .map(|e| e.sub_id)
}

/// The SIM of a thread's newest message, if the phone still has that SIM.
pub fn sim_for_thread(messages: &[super::Message], sims: &[super::SimInfo]) -> Option<i32> {
    messages
        .iter()
        .filter(|m| sims.iter().any(|s| s.sub_id == m.sub_id))
        .max_by_key(|m| m.date_ms)
        .map(|m| m.sub_id)
}

/// Which SIM a picker starts on: the first of `candidates`, in the caller's
/// order of preference, that names a SIM the phone still has. `None` when
/// there is none: the picker then shows the phone's default and
/// `DEFAULT_SIM` is sent.
pub fn preferred_sim(sims: &[super::SimInfo], candidates: &[Option<i32>]) -> Option<i32> {
    candidates
        .iter()
        .flatten()
        .copied()
        .find(|id| sims.iter().any(|s| s.sub_id == *id))
}

/// Candidates for a reply in a thread, best first: the SIM the daemon says
/// a reply uses (`Conversation.reply_sim`), the SIM of the newest loaded
/// message, the SIM the user last picked for messages on this phone.
pub fn reply_sim(
    sims: &[super::SimInfo],
    conversation: Option<i32>,
    newest_message: Option<i32>,
    remembered: Option<i32>,
) -> Option<i32> {
    preferred_sim(sims, &[conversation, newest_message, remembered])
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

    fn two_sims() -> Vec<SimInfo> {
        vec![
            SimInfo {
                sub_id: 5,
                carrier: "Telia".into(),
                ..Default::default()
            },
            SimInfo {
                sub_id: 9,
                carrier: "Lebara".into(),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn sim_names_prefer_what_the_phone_calls_them() {
        let mut sims = two_sims();
        assert_eq!(sim_choice_label(&sims, 1), "SIM 2 · Lebara");
        assert_eq!(sim_short_label(&sims, 9), "SIM 2");
        sims[1].display_name = "Work".into();
        sims[1].slot = Some(0);
        sims[0].slot = Some(1);
        assert_eq!(sim_choice_label(&sims, 1), "Work · Lebara");
        assert_eq!(sim_short_label(&sims, 9), "Work");
        assert_eq!(sim_label(&sims, 9), "Work · Lebara");
        // The slot, not the list position, numbers an unnamed SIM.
        assert_eq!(sim_choice_label(&sims, 0), "SIM 2 · Telia");
        // A name equal to the carrier is not repeated.
        sims[0].display_name = "telia".into();
        assert_eq!(sim_choice_label(&sims, 0), "telia");
        // One SIM, or a SIM that left the phone: no label.
        assert_eq!(sim_short_label(&sims[..1], 5), "");
        assert_eq!(sim_short_label(&sims, 77), "");
    }

    #[test]
    fn numbers_match_across_formats() {
        assert!(same_number("+45 11 22 33 44", "4511223344"));
        assert!(same_number("0151 2345678", "+49 151 2345678"));
        assert!(!same_number("112", "+45 11 22 31 12"));
        assert!(!same_number("", ""));
        assert!(!same_number("11223344", "11223345"));
    }

    #[test]
    fn sim_of_the_newest_log_entry_for_a_number() {
        let sims = two_sims();
        let log = |n: &str, date: u64, sub: i32| CallLogEntry {
            number: n.into(),
            date_ms: date,
            sub_id: sub,
            ..Default::default()
        };
        let entries = vec![
            log("+45 11 22 33 44", 10, 5),
            log("11 22 33 44", 30, 9),
            log("+45 99 99 99 99", 40, 5),
            // Newest, but that SIM is no longer in the phone.
            log("+45 11 22 33 44", 50, 3),
        ];
        assert_eq!(sim_for_number(&entries, "+4511223344", &sims), Some(9));
        assert_eq!(sim_for_number(&entries, "+45 99 99 99 99", &sims), Some(5));
        assert_eq!(sim_for_number(&entries, "+45 12 12 12 12", &sims), None);
        assert_eq!(sim_for_number(&entries, "", &sims), None);
    }

    #[test]
    fn sim_of_the_newest_message_in_a_thread() {
        let sims = two_sims();
        let msg = |date: u64, sub: i32| crate::backend::Message {
            date_ms: date,
            sub_id: sub,
            ..Default::default()
        };
        assert_eq!(
            sim_for_thread(&[msg(1, 5), msg(3, 9), msg(2, 5)], &sims),
            Some(9)
        );
        assert_eq!(sim_for_thread(&[msg(1, 5), msg(3, -1)], &sims), Some(5));
        assert_eq!(sim_for_thread(&[], &sims), None);
    }

    #[test]
    fn picker_order_is_peer_then_remembered_then_phone_default() {
        let sims = two_sims();
        assert_eq!(preferred_sim(&sims, &[Some(9), Some(5)]), Some(9));
        assert_eq!(preferred_sim(&sims, &[None, Some(9)]), Some(9));
        // A SIM that left the phone is skipped.
        assert_eq!(preferred_sim(&sims, &[Some(3), Some(9)]), Some(9));
        assert_eq!(preferred_sim(&sims, &[None, Some(3)]), None);
        // Nothing known: no SIM is picked for the user.
        assert_eq!(preferred_sim(&sims, &[None, None]), None);
        assert_eq!(preferred_sim(&[], &[Some(9), None]), None);
    }

    #[test]
    fn reply_sim_is_conversation_then_newest_message_then_remembered() {
        let sims = two_sims();
        assert_eq!(reply_sim(&sims, Some(9), Some(5), Some(5)), Some(9));
        // The daemon reports the phone's default (no SIM): the messages decide.
        assert_eq!(reply_sim(&sims, None, Some(5), Some(9)), Some(5));
        // The conversation's SIM left the phone.
        assert_eq!(reply_sim(&sims, Some(3), Some(5), Some(9)), Some(5));
        assert_eq!(reply_sim(&sims, Some(3), None, Some(9)), Some(9));
        assert_eq!(reply_sim(&sims, None, None, None), None);
        // A negative id from any source never names a SIM.
        assert_eq!(reply_sim(&sims, Some(-1), Some(-1), Some(-1)), None);
    }

    #[test]
    fn zero_is_a_real_sim_and_only_negative_ids_mean_default() {
        let mut sims = two_sims();
        sims[0].sub_id = 0;
        assert_eq!(preferred_sim(&sims, &[Some(0), Some(9)]), Some(0));
        assert_eq!(sim_short_label(&sims, 0), "SIM 1");
        assert_eq!(usable_sub_id(&sims, 0), 0);
        assert_eq!(usable_sub_id(&sims, 9), 9);
        assert_eq!(usable_sub_id(&sims, -1), DEFAULT_SIM);
        assert_eq!(usable_sub_id(&sims, -7), DEFAULT_SIM);
        // A SIM that left the phone: the phone decides.
        assert_eq!(usable_sub_id(&sims, 4), DEFAULT_SIM);
        // No SIM list (older phone app): the id is passed on.
        assert_eq!(usable_sub_id(&[], 4), 4);
        let msg = crate::backend::Message {
            sub_id: 0,
            date_ms: 1,
            ..Default::default()
        };
        assert_eq!(sim_for_thread(&[msg], &sims), Some(0));
    }

    #[test]
    fn dial_sim_errors_are_recognised_in_both_forms() {
        // `CallCommandFailed.error`.
        assert_eq!(dial_sim_error("choose_sim"), Some(DialSimError::ChooseSim));
        assert_eq!(
            dial_sim_error("unknown_sim"),
            Some(DialSimError::UnknownSim)
        );
        // The D-Bus error of `Dial`, as the backend reports it.
        assert_eq!(
            dial_sim_error("org.tether.Error.ChooseSim"),
            Some(DialSimError::ChooseSim)
        );
        assert_eq!(
            dial_sim_error("org.tether.Error.UnknownSim"),
            Some(DialSimError::UnknownSim)
        );
        assert_eq!(
            dial_sim_error("The phone could not place the call (no service)"),
            None
        );
        assert_eq!(dial_sim_error("org.tether.Error.Failed"), None);
        assert_eq!(dial_sim_error(""), None);
    }
}
