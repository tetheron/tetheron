// SPDX-License-Identifier: GPL-3.0-or-later
//! Typed forms of the Milestone 4 (enhanced tier) D-Bus surface from
//! `docs/reference/dbus-api.md` "Milestone 4 additions (enhanced tier)", plus the pure
//! helpers the UI needs around them: what to say and offer for each
//! `EnhancedState`, plain-language grant descriptions, the adb pairing QR
//! payload and pairing-code checks. GTK-free so it can be unit tested.

use super::DeviceSnapshot;
use crate::i18n::{gettext, gettext_f};

/// `AdbState` property of `org.tether.Daemon1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum AdbState {
    /// The daemon predates Milestone 4 (property absent).
    #[default]
    Unknown,
    /// No adb binary.
    Missing,
    /// Older than 34.0.0.
    TooOld,
    Ready,
}

impl AdbState {
    pub const ALL: [Self; 4] = [Self::Unknown, Self::Missing, Self::TooOld, Self::Ready];

    pub fn parse(s: &str) -> Self {
        match s {
            "missing" => Self::Missing,
            "too_old" => Self::TooOld,
            "ready" => Self::Ready,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Missing => "missing",
            Self::TooOld => "too_old",
            Self::Ready => "ready",
        }
    }

    /// One line for the preferences row and the wizard's problem page.
    pub fn summary(self, version: &str) -> String {
        match self {
            Self::Unknown => {
                gettext("This version of the Tetheron service has no phone screen support")
            }
            Self::Missing => gettext("The adb tool is not installed on this computer"),
            Self::TooOld if version.is_empty() => {
                gettext("The installed adb tool is too old (version 34 or newer is needed)")
            }
            Self::TooOld => {
                // Translators: {version} is a version number such as 33.0.3;
                // "adb" is the name of a program.
                gettext_f(
                    "adb {version} is too old (version 34 or newer is needed)",
                    &[("version", &version)],
                )
            }
            Self::Ready if version.is_empty() => gettext("adb is installed"),
            Self::Ready => format!("adb {version}"),
        }
    }
}

/// `EnhancedState` property of `org.tether.Device1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum EnhancedState {
    /// adb missing or too old (also: the daemon predates Milestone 4).
    #[default]
    Unavailable,
    /// No adb device linked.
    NotSetUp,
    /// Linked, Wireless debugging off and no USB.
    DebuggingOff,
    /// Linked, device not reachable.
    Offline,
    Unauthorized,
    /// Helper launching.
    Starting,
    Ready,
    Error,
}

/// What the "Phone screen" row offers for a state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnhancedAction {
    /// Open the set-up wizard.
    SetUp,
    /// `EnableWirelessDebugging()`.
    Rearm,
    /// `RestartHelper()`.
    Restart,
    /// Open the mirror window.
    OpenMirror,
}

impl EnhancedAction {
    pub fn label(self) -> String {
        match self {
            // Translators: these four are buttons next to the state of the
            // "phone screen" feature (verbs).
            Self::SetUp => gettext("Set up"),
            Self::Rearm => gettext("Turn on"),
            Self::Restart => gettext("Try again"),
            Self::OpenMirror => gettext("Open"),
        }
    }

    pub fn tooltip(self) -> String {
        match self {
            Self::SetUp => {
                gettext("Set up viewing and controlling the phone's screen from this computer")
            }
            Self::Rearm => gettext("Switch Wireless debugging back on, on the phone"),
            Self::Restart => gettext("Restart Tetheron's helper on the phone"),
            Self::OpenMirror => gettext("Show the phone's screen in a window"),
        }
    }
}

impl EnhancedState {
    pub const ALL: [Self; 8] = [
        Self::Unavailable,
        Self::NotSetUp,
        Self::DebuggingOff,
        Self::Offline,
        Self::Unauthorized,
        Self::Starting,
        Self::Ready,
        Self::Error,
    ];

    pub fn parse(s: &str) -> Self {
        match s {
            "not_set_up" => Self::NotSetUp,
            "debugging_off" => Self::DebuggingOff,
            "offline" => Self::Offline,
            "unauthorized" => Self::Unauthorized,
            "starting" => Self::Starting,
            "ready" => Self::Ready,
            "error" => Self::Error,
            _ => Self::Unavailable,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::NotSetUp => "not_set_up",
            Self::DebuggingOff => "debugging_off",
            Self::Offline => "offline",
            Self::Unauthorized => "unauthorized",
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Error => "error",
        }
    }

    /// Short row title.
    pub fn title(self) -> String {
        match self {
            Self::Unavailable => gettext("Phone screen is not available"),
            Self::NotSetUp => gettext("Not set up"),
            Self::DebuggingOff => gettext("Wireless debugging is off"),
            Self::Offline => gettext("Phone screen cannot reach the phone"),
            Self::Unauthorized => gettext("Waiting for permission on the phone"),
            Self::Starting => gettext("Getting the phone screen ready…"),
            Self::Ready => gettext("Phone screen is ready"),
            Self::Error => gettext("Phone screen stopped working"),
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Ready => "video-display-symbolic",
            Self::Unavailable | Self::Error => "dialog-warning-symbolic",
            Self::DebuggingOff | Self::Offline | Self::Unauthorized => "network-offline-symbolic",
            Self::NotSetUp | Self::Starting => "phone-symbolic",
        }
    }

    /// CSS class for the row icon.
    pub fn icon_class(self) -> &'static str {
        match self {
            Self::Ready => "success",
            Self::DebuggingOff | Self::Offline | Self::Unauthorized | Self::Error => "warning",
            _ => "dim-label",
        }
    }

    /// The helper is being started; show a spinner.
    pub fn is_busy(self) -> bool {
        self == Self::Starting
    }
}

/// How the linked adb device is attached (`AdbTransport`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum AdbTransport {
    #[default]
    None,
    Usb,
    Wifi,
}

impl AdbTransport {
    pub fn parse(s: &str) -> Self {
        match s {
            "usb" => Self::Usb,
            "wifi" => Self::Wifi,
            _ => Self::None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Usb => "usb",
            Self::Wifi => "wifi",
        }
    }
}

/// Everything the row shows for one device: title, explanation, action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnhancedStatus {
    pub title: String,
    pub description: String,
    pub action: Option<EnhancedAction>,
}

/// State → UI text. `detail` (`EnhancedDetail`) is appended where the daemon
/// documents one (`error`, `unauthorized`, `debugging_off`).
pub fn enhanced_status(d: &DeviceSnapshot, adb: AdbState, adb_version: &str) -> EnhancedStatus {
    let state = d.enhanced_state;
    let with_detail = |text: String| {
        let detail = d.enhanced_detail.trim();
        if detail.is_empty() {
            text
        } else {
            format!("{text} ({detail})")
        }
    };
    let (description, action) = match state {
        EnhancedState::Unavailable => (
            match adb {
                AdbState::Missing => gettext(
                    "Showing the phone's screen needs the adb tool. Install the \
                     “adb” package on this computer, then try again.",
                ),
                AdbState::TooOld if adb_version.is_empty() => gettext(
                    "The installed adb tool is too old (version 34 or newer is needed). \
                     Install a newer “adb” package, then try again.",
                ),
                // Translators: {version} is a version number such as 33.0.3;
                // "adb" is the name of a program and of a package.
                AdbState::TooOld => gettext_f(
                    "adb {version} is too old (version 34 or newer is needed). \
                     Install a newer “adb” package, then try again.",
                    &[("version", &adb_version)],
                ),
                _ => gettext("Showing the phone's screen is not available on this computer."),
            },
            Some(EnhancedAction::SetUp),
        ),
        EnhancedState::NotSetUp => (
            gettext(
                "See and control your phone's screen from this computer. Set-up takes a minute and \
                 is done once.",
            ),
            Some(EnhancedAction::SetUp),
        ),
        EnhancedState::DebuggingOff if d.can_rearm_adb => (
            with_detail(gettext(
                "The phone switched Wireless debugging off (Samsung phones do this after a \
                 restart). Tetheron can turn it back on.",
            )),
            Some(EnhancedAction::Rearm),
        ),
        EnhancedState::DebuggingOff => (
            with_detail(gettext(
                "The phone switched Wireless debugging off (Samsung phones do this after a \
                 restart). Turn it on again under Settings → Developer options → Wireless \
                 debugging, or connect the phone by USB.",
            )),
            None,
        ),
        // Also reported while adb is fine but the Tether session is down.
        EnhancedState::Offline if !d.connected => (
            gettext(
                "The phone is not connected to Tetheron right now. The phone screen comes back \
                 when it reconnects.",
            ),
            None,
        ),
        EnhancedState::Offline => (
            gettext(
                "Tetheron cannot reach the phone for screen sharing. Check that the phone and this \
                 computer are on the same Wi-Fi network, or connect the phone by USB.",
            ),
            Some(EnhancedAction::Restart),
        ),
        EnhancedState::Unauthorized => (
            with_detail(gettext(
                "Unlock the phone and allow debugging for this computer when it asks. If no \
                 question appears, run the set-up again.",
            )),
            Some(EnhancedAction::SetUp),
        ),
        EnhancedState::Starting => (gettext("Starting Tetheron's helper on the phone."), None),
        EnhancedState::Ready => (
            match d.adb_transport {
                AdbTransport::Usb => gettext("Connected over USB."),
                AdbTransport::Wifi => gettext("Connected over Wi-Fi."),
                AdbTransport::None => gettext("Connected."),
            },
            Some(EnhancedAction::OpenMirror),
        ),
        EnhancedState::Error => (
            if d.enhanced_detail.trim().is_empty() {
                gettext("Tetheron's helper on the phone stopped unexpectedly.")
            } else {
                d.enhanced_detail.trim().to_owned()
            },
            Some(EnhancedAction::Restart),
        ),
    };
    EnhancedStatus {
        title: state.title(),
        description,
        action,
    }
}

/// Ability names from `ShellHello.abilities`.
pub const ABILITY_MIRROR: &str = "mirror.main";
pub const ABILITY_INPUT: &str = "mirror.input";
pub const ABILITY_SCREEN_OFF: &str = "mirror.screen_off";
pub const ABILITY_GRANTS: &str = "grants";

/// What the helper can do on this phone (hidden when missing).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EnhancedCaps {
    pub mirror: bool,
    pub input: bool,
    pub screen_off: bool,
    pub grants: bool,
}

impl EnhancedCaps {
    pub fn of(d: &DeviceSnapshot) -> Self {
        let ready = d.enhanced_state == EnhancedState::Ready;
        let has = |a: &str| ready && d.enhanced_abilities.iter().any(|x| x == a);
        Self {
            mirror: has(ABILITY_MIRROR),
            input: has(ABILITY_INPUT),
            screen_off: has(ABILITY_SCREEN_OFF),
            grants: has(ABILITY_GRANTS),
        }
    }
}

/// Should the "Phone screen" section be shown for this device at all?
pub fn enhanced_section_visible(d: &DeviceSnapshot, adb: AdbState) -> bool {
    use super::DeviceKind;
    adb != AdbState::Unknown
        && d.paired
        && matches!(d.kind, DeviceKind::Phone | DeviceKind::Tablet)
        && (d.has_capability("enhance") || d.enhanced_state != EnhancedState::Unavailable)
}

/// One entry of the `Mirrors` property.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MirrorInfo {
    pub id: String,
    /// `main` or `app`.
    pub kind: String,
    pub package: String,
    pub screen_off: bool,
    /// The Android display being shown (0 = the phone's own screen).
    pub display_id: u32,
}

/// `StartMirror` options. `None` = leave to the daemon/helper default.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MirrorOptions {
    pub screen_off: bool,
    pub stay_awake: Option<bool>,
    pub show_touches: Option<bool>,
    /// Longest side in pixels.
    pub max_size: Option<u32>,
    pub max_fps: Option<u32>,
    /// bit/s.
    pub bitrate: Option<u32>,
    /// `h264`.
    pub codec: Option<String>,
    /// Package to open in its own virtual display (app mirror, M4.2).
    pub app: Option<String>,
    /// Size of that display in pixels.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Density of that display; `None` = derived from the phone.
    pub dpi: Option<u32>,
}

/// `ConfigureMirror` options; unset fields are left unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MirrorConfig {
    pub screen_off: Option<bool>,
    pub bitrate: Option<u32>,
    pub max_size: Option<u32>,
    pub request_keyframe: bool,
    /// Resize an app mirror's display (both or neither).
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Human text for a `MirrorEnded` reason.
pub fn mirror_end_text(reason: &str) -> String {
    let code = reason.split(':').next().unwrap_or_default().trim();
    match code {
        "" | "stopped" => gettext("The phone screen was closed."),
        "encoder_error" => gettext("The phone could not keep encoding its screen."),
        "display_removed" => gettext("The display that was shown is gone."),
        "socket_closed" | "closed" => gettext("The connection to the phone was lost."),
        "helper_exited" => gettext("Tetheron's helper on the phone stopped."),
        "app_closed" => gettext("The app was closed on the phone."),
        "busy" => gettext("The phone screen is already shown somewhere else."),
        // Translators: {reason} is a short technical reason from the phone.
        _ => gettext_f(
            "The phone screen stopped: {reason}",
            &[("reason", &reason.trim())],
        ),
    }
}

/// `AdbPairingChanged` stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum AdbPairingStage {
    /// For the phone to scan the QR or show a code.
    #[default]
    Waiting,
    Pairing,
    Connecting,
    Linking,
    Done,
    Failed,
}

impl AdbPairingStage {
    pub const ALL: [Self; 6] = [
        Self::Waiting,
        Self::Pairing,
        Self::Connecting,
        Self::Linking,
        Self::Done,
        Self::Failed,
    ];

    pub fn parse(s: &str) -> Self {
        match s {
            "pairing" => Self::Pairing,
            "connecting" => Self::Connecting,
            "linking" => Self::Linking,
            "done" => Self::Done,
            "failed" | "error" => Self::Failed,
            _ => Self::Waiting,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Pairing => "pairing",
            Self::Connecting => "connecting",
            Self::Linking => "linking",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    pub fn in_progress(self) -> bool {
        !matches!(self, Self::Done | Self::Failed)
    }

    /// 0-based position for the step indicator.
    pub fn step(self) -> u32 {
        match self {
            Self::Waiting => 0,
            Self::Pairing => 1,
            Self::Connecting => 2,
            Self::Linking | Self::Done | Self::Failed => 3,
        }
    }

    /// Progress line under the QR code.
    pub fn status(self, detail: &str) -> String {
        match self {
            Self::Waiting => gettext("Waiting for the phone to scan the code…"),
            Self::Pairing => gettext("The phone answered. Pairing…"),
            Self::Connecting => gettext("Paired. Connecting to the phone…"),
            Self::Linking => gettext("Connected. Checking that it is the same phone…"),
            Self::Done => gettext("Paired with the phone."),
            Self::Failed if detail.trim().is_empty() => gettext("Pairing did not work."),
            // Translators: {error} is an error message from the adb tool.
            Self::Failed => gettext_f(
                "Pairing did not work: {error}",
                &[("error", &detail.trim())],
            ),
        }
    }
}

/// One entry of `GetGrants` / `ApplyGrants`: `(name, granted, detail)`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GrantItem {
    pub name: String,
    pub granted: bool,
    /// Error text when not granted.
    pub detail: String,
}

/// Plain-language `(title, description)` of a grant item from the fixed list
/// in `shell.proto`. Unknown names fall back to the name itself.
pub fn grant_text(name: &str) -> (String, String) {
    let (title, description) = match name {
        "notification_listener" => (
            gettext("Notification access"),
            gettext(
                "Lets the Tetheron app read your notifications so they can appear on this \
                 computer.",
            ),
        ),
        "battery_whitelist" => (
            gettext("Keep running in the background"),
            gettext("Stops Android from putting the Tetheron app to sleep to save battery."),
        ),
        "runtime_permissions" => (
            gettext("App permissions"),
            gettext(
                "Allows everything the Tetheron app asks for (messages, contacts, call log, \
                 photos, phone) in one go instead of one prompt each.",
            ),
        ),
        "manage_external_storage" => (
            gettext("All files access"),
            gettext(
                "Lets the Tetheron app read and save files anywhere in the phone's shared storage.",
            ),
        ),
        "read_logs" => (
            gettext("Read system logs"),
            gettext(
                "Lets the Tetheron app read the phone's log, which helps when reporting problems.",
            ),
        ),
        "system_alert_window" => (
            gettext("Display over other apps"),
            gettext(
                "Lets the Tetheron app show its own windows on top of other apps, for example when \
                 the phone is being found.",
            ),
        ),
        "sensitive_notifications" => (
            gettext("Sensitive notifications"),
            gettext(
                "Lets one-time codes and other notifications that Android hides from apps reach \
                 this computer.",
            ),
        ),
        "manage_ongoing_calls" => (
            gettext("Call controls"),
            gettext(
                "Lets the Tetheron app answer and end calls and switch where their sound plays.",
            ),
        ),
        "write_secure_settings" => (
            gettext("Change protected settings"),
            gettext(
                "Lets the Tetheron app switch Wireless debugging back on by itself after the phone \
                 restarts, so the phone screen keeps working.",
            ),
        ),
        other => return (other.replace('_', " "), String::new()),
    };
    (title, description)
}

/// Names of the grants that are not granted yet.
pub fn missing_grants(items: &[GrantItem]) -> Vec<String> {
    items
        .iter()
        .filter(|g| !g.granted)
        .map(|g| g.name.clone())
        .collect()
}

/// Merge an `ApplyGrants` answer (which may cover a subset) into the list.
pub fn merge_grants(list: &mut Vec<GrantItem>, update: Vec<GrantItem>) {
    for item in update {
        match list.iter_mut().find(|g| g.name == item.name) {
            Some(existing) => *existing = item,
            None => list.push(item),
        }
    }
}

/// The Wireless debugging pairing QR payload the phone's scanner expects:
/// `WIFI:T:ADB;S:<service name>;P:<password>;;`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbQrPayload {
    pub service: String,
    pub password: String,
}

impl AdbQrPayload {
    /// Parse and validate a payload from `StartAdbPairing`. Returns `None`
    /// for anything the phone's "Pair device with QR code" would not accept.
    pub fn parse(payload: &str) -> Option<Self> {
        let rest = payload.trim().strip_prefix("WIFI:")?;
        let rest = rest.strip_suffix(";;")?;
        let mut kind = None;
        let mut service = None;
        let mut password = None;
        for field in rest.split(';') {
            let (key, value) = field.split_once(':')?;
            match key {
                "T" => kind = Some(value),
                "S" => service = Some(value),
                "P" => password = Some(value),
                _ => {}
            }
        }
        if kind != Some("ADB") {
            return None;
        }
        let service = service.filter(|s| !s.is_empty())?;
        let password = password.filter(|p| !p.is_empty())?;
        Some(Self {
            service: service.to_owned(),
            password: password.to_owned(),
        })
    }
}

/// Keep the digits of what the user typed ("123 456", "123-456"); `Some`
/// when exactly six remain.
pub fn normalize_pairing_code(input: &str) -> Option<String> {
    if input
        .chars()
        .any(|c| !(c.is_ascii_digit() || c.is_whitespace() || c == '-'))
    {
        return None;
    }
    let digits: String = input.chars().filter(char::is_ascii_digit).collect();
    (digits.len() == 6).then_some(digits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::DeviceKind;

    fn phone(state: EnhancedState) -> DeviceSnapshot {
        DeviceSnapshot {
            connected: true,
            kind: DeviceKind::Phone,
            paired: true,
            capabilities: vec!["enhance".into()],
            enhanced_state: state,
            ..Default::default()
        }
    }

    #[test]
    fn enums_round_trip() {
        for s in EnhancedState::ALL {
            assert_eq!(EnhancedState::parse(s.as_str()), s);
            assert!(!s.title().is_empty());
        }
        for s in AdbState::ALL {
            assert_eq!(AdbState::parse(s.as_str()), s);
        }
        for s in AdbPairingStage::ALL {
            assert_eq!(AdbPairingStage::parse(s.as_str()), s);
            assert!(!s.status("").is_empty());
        }
        for t in [AdbTransport::None, AdbTransport::Usb, AdbTransport::Wifi] {
            assert_eq!(AdbTransport::parse(t.as_str()), t);
        }
        assert_eq!(EnhancedState::parse("garbage"), EnhancedState::Unavailable);
        assert_eq!(AdbState::parse(""), AdbState::Unknown);
        assert!(AdbPairingStage::Linking.in_progress());
        assert!(!AdbPairingStage::Failed.in_progress());
    }

    #[test]
    fn every_state_has_text_and_the_right_action() {
        let expect = [
            (EnhancedState::Unavailable, Some(EnhancedAction::SetUp)),
            (EnhancedState::NotSetUp, Some(EnhancedAction::SetUp)),
            (EnhancedState::DebuggingOff, None),
            (EnhancedState::Offline, Some(EnhancedAction::Restart)),
            (EnhancedState::Unauthorized, Some(EnhancedAction::SetUp)),
            (EnhancedState::Starting, None),
            (EnhancedState::Ready, Some(EnhancedAction::OpenMirror)),
            (EnhancedState::Error, Some(EnhancedAction::Restart)),
        ];
        for (state, action) in expect {
            let st = enhanced_status(&phone(state), AdbState::Ready, "34.0.4");
            assert_eq!(st.action, action, "{state:?}");
            assert!(!st.description.is_empty(), "{state:?}");
            assert_eq!(st.title, state.title());
        }
    }

    #[test]
    fn debugging_off_offers_rearm_only_when_possible() {
        let mut d = phone(EnhancedState::DebuggingOff);
        let st = enhanced_status(&d, AdbState::Ready, "");
        assert_eq!(st.action, None);
        assert!(st.description.contains("Developer options"));
        d.can_rearm_adb = true;
        d.enhanced_detail = "port closed".into();
        let st = enhanced_status(&d, AdbState::Ready, "");
        assert_eq!(st.action, Some(EnhancedAction::Rearm));
        assert!(st.description.ends_with("(port closed)"));
    }

    #[test]
    fn offline_without_a_session_only_explains() {
        let mut d = phone(EnhancedState::Offline);
        d.connected = false;
        let st = enhanced_status(&d, AdbState::Ready, "");
        assert_eq!(st.action, None);
        assert!(st.description.contains("not connected"));
    }

    #[test]
    fn unavailable_explains_the_adb_problem() {
        let d = phone(EnhancedState::Unavailable);
        let missing = enhanced_status(&d, AdbState::Missing, "");
        assert!(missing.description.contains("Install"));
        let old = enhanced_status(&d, AdbState::TooOld, "33.0.3");
        assert!(old.description.contains("33.0.3"));
    }

    #[test]
    fn error_and_ready_details() {
        let mut d = phone(EnhancedState::Error);
        d.enhanced_detail = "helper exited with 1".into();
        assert_eq!(
            enhanced_status(&d, AdbState::Ready, "").description,
            "helper exited with 1"
        );
        let mut d = phone(EnhancedState::Ready);
        d.adb_transport = AdbTransport::Usb;
        assert!(enhanced_status(&d, AdbState::Ready, "")
            .description
            .contains("USB"));
    }

    #[test]
    fn caps_need_ready_and_the_ability() {
        let mut d = phone(EnhancedState::Starting);
        d.enhanced_abilities = vec![ABILITY_MIRROR.into(), ABILITY_INPUT.into()];
        assert_eq!(EnhancedCaps::of(&d), EnhancedCaps::default());
        d.enhanced_state = EnhancedState::Ready;
        let caps = EnhancedCaps::of(&d);
        assert!(caps.mirror && caps.input);
        assert!(!caps.screen_off && !caps.grants);
    }

    #[test]
    fn section_visibility() {
        let d = phone(EnhancedState::NotSetUp);
        assert!(enhanced_section_visible(&d, AdbState::Ready));
        assert!(enhanced_section_visible(&d, AdbState::Missing));
        // Daemon without M4.
        assert!(!enhanced_section_visible(&d, AdbState::Unknown));
        let mut desktop = d.clone();
        desktop.kind = DeviceKind::Desktop;
        assert!(!enhanced_section_visible(&desktop, AdbState::Ready));
        let mut unpaired = d.clone();
        unpaired.paired = false;
        assert!(!enhanced_section_visible(&unpaired, AdbState::Ready));
        // An old app without the capability and nothing linked: hidden.
        let mut old_app = phone(EnhancedState::Unavailable);
        old_app.capabilities.clear();
        assert!(!enhanced_section_visible(&old_app, AdbState::Ready));
    }

    #[test]
    fn qr_payload_parsing() {
        let p = AdbQrPayload::parse("WIFI:T:ADB;S:studio-tether-1a2b3c;P:Xk3;9".trim());
        assert!(p.is_none(), "missing terminator");
        let p = AdbQrPayload::parse("WIFI:T:ADB;S:studio-tether-1a2b3c;P:Xk39qZ;;").unwrap();
        assert_eq!(p.service, "studio-tether-1a2b3c");
        assert_eq!(p.password, "Xk39qZ");
        // Field order does not matter; whitespace around is tolerated.
        let p = AdbQrPayload::parse(" WIFI:S:name;T:ADB;P:pw;;\n").unwrap();
        assert_eq!((p.service.as_str(), p.password.as_str()), ("name", "pw"));
        // A normal Wi-Fi QR, a Tether pairing URI and incomplete payloads are refused.
        assert!(AdbQrPayload::parse("WIFI:T:WPA;S:home;P:secret;;").is_none());
        assert!(AdbQrPayload::parse("tether://pair?v=1").is_none());
        assert!(AdbQrPayload::parse("WIFI:T:ADB;S:;P:pw;;").is_none());
        assert!(AdbQrPayload::parse("WIFI:T:ADB;S:name;;").is_none());
        assert!(AdbQrPayload::parse("").is_none());
    }

    #[test]
    fn pairing_code_normalisation() {
        assert_eq!(normalize_pairing_code("123456").as_deref(), Some("123456"));
        assert_eq!(
            normalize_pairing_code(" 123 456 ").as_deref(),
            Some("123456")
        );
        assert_eq!(normalize_pairing_code("123-456").as_deref(), Some("123456"));
        assert_eq!(normalize_pairing_code("12345"), None);
        assert_eq!(normalize_pairing_code("1234567"), None);
        assert_eq!(normalize_pairing_code("12a456"), None);
        assert_eq!(normalize_pairing_code(""), None);
    }

    #[test]
    fn grants_text_and_merge() {
        for name in [
            "notification_listener",
            "battery_whitelist",
            "runtime_permissions",
            "manage_external_storage",
            "read_logs",
            "system_alert_window",
            "sensitive_notifications",
            "manage_ongoing_calls",
            "write_secure_settings",
        ] {
            let (title, description) = grant_text(name);
            assert!(!title.is_empty() && !title.contains('_'), "{name}");
            assert!(!description.is_empty(), "{name}");
        }
        assert_eq!(
            grant_text("new_thing"),
            ("new thing".to_owned(), String::new())
        );

        let mut list = vec![
            GrantItem {
                name: "a".into(),
                granted: false,
                detail: String::new(),
            },
            GrantItem {
                name: "b".into(),
                granted: true,
                detail: String::new(),
            },
        ];
        assert_eq!(missing_grants(&list), ["a"]);
        merge_grants(
            &mut list,
            vec![
                GrantItem {
                    name: "a".into(),
                    granted: true,
                    detail: String::new(),
                },
                GrantItem {
                    name: "c".into(),
                    granted: false,
                    detail: "denied".into(),
                },
            ],
        );
        assert_eq!(list.len(), 3);
        assert_eq!(missing_grants(&list), ["c"]);
    }

    #[test]
    fn mirror_end_reasons() {
        assert!(mirror_end_text("socket_closed").contains("lost"));
        assert!(mirror_end_text("encoder_error: codec died").contains("encoding"));
        assert!(mirror_end_text("weird").contains("weird"));
        assert!(mirror_end_text("helper_exited").contains("helper"));
        assert!(!mirror_end_text("").is_empty());
    }
}
