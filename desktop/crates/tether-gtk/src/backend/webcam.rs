// SPDX-License-Identifier: GPL-3.0-or-later
//! Typed forms of the Milestone 4.3 D-Bus surface ("M4.3 members" in
//! `docs/reference/dbus-api.md`, ADR-0019): the machine's virtual camera device
//! (`Daemon1.WebcamSetup*`), the per-phone webcam switch, its cameras and
//! settings, plus the pure helpers around them (wording, camera choice,
//! what the set-up dialog offers). GTK-free so it can be unit tested.

use super::{BackendError, DeviceSnapshot, EnhancedState};
use crate::i18n::{gettext, gettext_f};

/// Helper ability that makes the webcam available.
pub const ABILITY_CAMERA: &str = "camera";

/// The name call apps show for the virtual camera.
pub const CAMERA_LABEL: &str = "Tether Phone Camera";

/// What the set-up dialog offers to copy when the kernel module is missing:
/// this distribution's command for the `v4l2loopback` packages. `None` on a
/// distribution whose package manager is not known.
pub fn install_command() -> Option<&'static str> {
    tether_distro::family().v4l2loopback_command()
}

// --- The machine's virtual camera device ------------------------------------------

/// `WebcamSetupState` property of `org.tether.Daemon1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum WebcamSetupState {
    /// The daemon predates Milestone 4.3: the feature is hidden.
    #[default]
    Unknown,
    /// Built without the `webcam` feature, or no `v4l2sink`.
    Unsupported,
    /// No `v4l2loopback` module for the running kernel.
    NotInstalled,
    NotLoaded,
    /// Module loaded, but no device for Tether.
    NoDevice,
    Ready,
}

impl WebcamSetupState {
    pub const ALL: [Self; 6] = [
        Self::Unknown,
        Self::Unsupported,
        Self::NotInstalled,
        Self::NotLoaded,
        Self::NoDevice,
        Self::Ready,
    ];

    pub fn parse(s: &str) -> Self {
        match s {
            "unsupported" => Self::Unsupported,
            "not_installed" => Self::NotInstalled,
            "not_loaded" => Self::NotLoaded,
            "no_device" => Self::NoDevice,
            "ready" => Self::Ready,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Unsupported => "unsupported",
            Self::NotInstalled => "not_installed",
            Self::NotLoaded => "not_loaded",
            Self::NoDevice => "no_device",
            Self::Ready => "ready",
        }
    }
}

/// The `Webcam*` properties of `org.tether.Daemon1`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WebcamSetup {
    pub state: WebcamSetupState,
    /// `WebcamSetupDetail`: reason or next step, in the daemon's words.
    pub detail: String,
    /// `WebcamDevice`: e.g. `/dev/video42`; empty unless `ready`.
    pub device: String,
    /// `WebcamPersistent`: the load-at-boot files exist.
    pub persistent: bool,
    /// `WebcamOwner`: id of the phone whose switch is on, or empty.
    pub owner: String,
}

/// `action` argument of `SetUpWebcam`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebcamSetupAction {
    /// Create the device now.
    Load,
    /// `Load`, and create it at every boot.
    Persist,
    /// Delete the boot files.
    Remove,
}

impl WebcamSetupAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Load => "load",
            Self::Persist => "persist",
            Self::Remove => "remove",
        }
    }
}

/// What the "at every start" row of the set-up dialog is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootChoice {
    /// Nothing to choose (module missing, unsupported).
    Hidden,
    /// A switch that decides between `load` and `persist` for "Set up".
    Choose,
    /// Ready, but gone after a restart: offer `persist`.
    Enable,
    /// The boot files exist: offer `remove`.
    Disable,
}

/// What the set-up dialog shows for a [`WebcamSetup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupView {
    pub title: String,
    pub description: String,
    /// Show [`install_command`] with a copy button.
    pub show_command: bool,
    /// Offer "Set up" (`load` / `persist`).
    pub can_set_up: bool,
    pub boot: BootChoice,
}

/// The set-up dialog's content for the machine's state, on this
/// distribution.
pub fn setup_view(setup: &WebcamSetup) -> SetupView {
    setup_view_for(setup, tether_distro::family())
}

/// [`setup_view`] for a given distribution family.
pub fn setup_view_for(setup: &WebcamSetup, family: tether_distro::Family) -> SetupView {
    let boot_when_missing = if setup.persistent {
        BootChoice::Disable
    } else {
        BootChoice::Hidden
    };
    match setup.state {
        WebcamSetupState::Ready => SetupView {
            title: gettext("The virtual camera is ready"),
            description: if setup.device.is_empty() {
                // Translators: {camera} is the name of the virtual camera,
                // "Tether Phone Camera".
                gettext_f(
                    "Call apps list it as “{camera}”.",
                    &[("camera", &CAMERA_LABEL)],
                )
            } else {
                // Translators: {camera} is the name of the virtual camera,
                // "Tether Phone Camera"; {device} is a path such as
                // /dev/video42.
                gettext_f(
                    "Call apps list it as “{camera}” ({device}).",
                    &[("camera", &CAMERA_LABEL), ("device", &setup.device)],
                )
            },
            show_command: false,
            can_set_up: false,
            boot: if setup.persistent {
                BootChoice::Disable
            } else {
                BootChoice::Enable
            },
        },
        WebcamSetupState::NotInstalled => SetupView {
            title: gettext("One package is missing"),
            description: {
                let mut text = if family.v4l2loopback_command().is_some() {
                    gettext(
                        "The virtual camera needs the kernel module “v4l2loopback”, which is \
                         not installed for the running system. Install it with this command \
                         in a terminal, then check again.",
                    )
                } else {
                    gettext(
                        "The virtual camera needs the kernel module “v4l2loopback”, which is \
                         not installed for the running system. Install it with your \
                         distribution's package manager, then check again.",
                    )
                };
                let note = family.v4l2loopback_note();
                if !note.is_empty() {
                    text.push(' ');
                    text.push_str(&note);
                }
                text
            },
            show_command: family.v4l2loopback_command().is_some(),
            can_set_up: false,
            boot: boot_when_missing,
        },
        WebcamSetupState::NotLoaded => SetupView {
            title: gettext("The virtual camera is not set up yet"),
            description: gettext(
                "Everything needed is installed. Setting it up asks for your password \
                 once, because adding a camera device needs administrator rights.",
            ),
            show_command: false,
            can_set_up: true,
            boot: if setup.persistent {
                BootChoice::Disable
            } else {
                BootChoice::Choose
            },
        },
        WebcamSetupState::NoDevice => SetupView {
            title: gettext("The virtual camera is not set up yet"),
            description: gettext(
                "Another program already uses virtual cameras on this computer, but \
                 there is none for Tetheron yet. Setting it up asks for your password \
                 once and adds one.",
            ),
            show_command: false,
            can_set_up: true,
            boot: if setup.persistent {
                BootChoice::Disable
            } else {
                BootChoice::Choose
            },
        },
        WebcamSetupState::Unsupported | WebcamSetupState::Unknown => SetupView {
            title: gettext("Not available on this computer"),
            description: gettext(
                "The Tetheron service on this computer was built without webcam \
                 support, or a part it needs (GStreamer “v4l2sink”) is missing.",
            ),
            show_command: false,
            can_set_up: false,
            boot: boot_when_missing,
        },
    }
}

/// Which `SetUpWebcam` action "Set up" runs, given the "at every start"
/// switch.
pub fn set_up_action(setup: &WebcamSetup, at_every_start: bool) -> WebcamSetupAction {
    if at_every_start || setup.persistent {
        WebcamSetupAction::Persist
    } else {
        WebcamSetupAction::Load
    }
}

/// One line for the "Virtual camera" row on the device page.
pub fn setup_summary(setup: &WebcamSetup) -> String {
    match setup.state {
        // Translators: in these four, "Ready" is the state of the virtual
        // camera, {device} is a path such as /dev/video42, and the part
        // after the dot says how long the camera exists: created again each
        // time the computer starts, or gone after the next restart.
        WebcamSetupState::Ready => match (setup.device.is_empty(), setup.persistent) {
            (true, true) => gettext("Ready · created at every start"),
            (true, false) => gettext("Ready · until the next restart"),
            (false, true) => gettext_f(
                "Ready ({device}) · created at every start",
                &[("device", &setup.device)],
            ),
            (false, false) => gettext_f(
                "Ready ({device}) · until the next restart",
                &[("device", &setup.device)],
            ),
        },
        WebcamSetupState::NotInstalled => {
            gettext("Needs a package that is not installed on this computer")
        }
        WebcamSetupState::NotLoaded | WebcamSetupState::NoDevice => {
            gettext("Not set up yet on this computer")
        }
        WebcamSetupState::Unsupported | WebcamSetupState::Unknown => {
            gettext("Not available on this computer")
        }
    }
}

/// Did a `SetUpWebcam` call end because the password prompt was dismissed?
/// (`org.tether.Error.Failed` with the message `cancelled`.)
pub fn is_cancelled(e: &BackendError) -> bool {
    matches!(e, BackendError::Daemon(m) if m.trim().eq_ignore_ascii_case("cancelled"))
}

// --- The phone's webcam -------------------------------------------------------------

/// `WebcamState` property of `org.tether.Device1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum WebcamState {
    #[default]
    Off,
    Starting,
    Streaming,
    Unsupported,
    Error,
}

impl WebcamState {
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::Starting,
        Self::Streaming,
        Self::Unsupported,
        Self::Error,
    ];

    pub fn parse(s: &str) -> Self {
        match s {
            "starting" => Self::Starting,
            "streaming" => Self::Streaming,
            "unsupported" => Self::Unsupported,
            "error" => Self::Error,
            _ => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Starting => "starting",
            Self::Streaming => "streaming",
            Self::Unsupported => "unsupported",
            Self::Error => "error",
        }
    }
}

/// `WebcamInfo` property: what is streaming right now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WebcamInfo {
    /// Camera2 id.
    pub camera: String,
    /// `front`, `back` or `external`.
    pub facing: String,
    /// What the phone sends.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The V4L2 device format.
    pub out_width: u32,
    pub out_height: u32,
    pub out_fps: u32,
    pub decoder: String,
}

/// One entry of the `Cameras` property.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CameraInfo {
    /// Camera2 id.
    pub id: String,
    /// `front`, `back` or `external`.
    pub facing: String,
    pub sensor_orientation: u32,
    pub sizes: Vec<(u32, u32)>,
    pub fps: Vec<u32>,
    pub torch: bool,
    /// 1.0 = cannot zoom.
    pub max_zoom: f64,
}

// The zoom factors come from the daemon and are never NaN.
impl Eq for CameraInfo {}

impl CameraInfo {
    pub fn can_zoom(&self) -> bool {
        self.max_zoom > 1.0
    }
}

/// `WebcamSettings` property.
#[derive(Debug, Clone, PartialEq)]
pub struct WebcamSettings {
    /// `front`, `back` or a Camera2 id.
    pub camera: String,
    /// 0, 90, 180 or 270, clockwise.
    pub rotation: u32,
    /// Mirror horizontally.
    pub flip: bool,
    pub torch: bool,
    /// 1.0 = none.
    pub zoom: f64,
}

impl Eq for WebcamSettings {}

impl Default for WebcamSettings {
    fn default() -> Self {
        Self {
            camera: "back".into(),
            rotation: 0,
            flip: false,
            torch: false,
            zoom: 1.0,
        }
    }
}

/// `ConfigureWebcam` argument: only what is set travels.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WebcamConfig {
    pub camera: Option<String>,
    pub rotation: Option<u32>,
    pub flip: Option<bool>,
    pub torch: Option<bool>,
    pub zoom: Option<f64>,
}

impl WebcamConfig {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Is the webcam section worth showing for this device?
pub fn webcam_visible(d: &DeviceSnapshot, setup: &WebcamSetup) -> bool {
    setup.state != WebcamSetupState::Unknown
        && (d.webcam
            || d.webcam_state != WebcamState::Off
            || (d.enhanced_state == EnhancedState::Ready
                && d.enhanced_abilities.iter().any(|a| a == ABILITY_CAMERA)))
}

/// The line under "Use as webcam".
pub fn webcam_text(d: &DeviceSnapshot, setup: &WebcamSetup) -> String {
    let detail = d.webcam_detail.trim();
    let with_detail = |text: String| {
        if detail.is_empty() {
            text
        } else {
            format!("{text} ({detail})")
        }
    };
    match d.webcam_state {
        // Switched on but not streaming: the daemon says why in the detail.
        WebcamState::Off | WebcamState::Starting if d.webcam && !detail.is_empty() => {
            detail.to_owned()
        }
        WebcamState::Off if d.webcam && setup.state != WebcamSetupState::Ready => {
            gettext("Set up the virtual camera first.")
        }
        WebcamState::Off if d.webcam && d.enhanced_state != EnhancedState::Ready => {
            gettext("Starts when the phone screen is ready.")
        }
        WebcamState::Off if d.webcam => gettext("Starting…"),
        WebcamState::Off => gettext(
            "Video call apps on this computer can use the phone's camera. The \
             camera stays on for as long as this is switched on.",
        ),
        WebcamState::Starting => gettext("Starting…"),
        WebcamState::Streaming => {
            // Translators: {camera} is the name of the virtual camera,
            // "Tether Phone Camera".
            gettext_f(
                "On. Choose “{camera}” as the camera in the call app.",
                &[("camera", &CAMERA_LABEL)],
            )
        }
        WebcamState::Unsupported => {
            with_detail(gettext("This phone's camera cannot be used as a webcam."))
        }
        WebcamState::Error => with_detail(gettext("The phone's camera could not be started.")),
    }
}

fn facing_label(facing: &str) -> String {
    match facing {
        "front" => gettext("Front camera"),
        "back" => gettext("Back camera"),
        "external" => gettext("External camera"),
        _ => gettext("Camera"),
    }
}

/// One entry of the camera chooser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraChoice {
    /// What `ConfigureWebcam` gets as `camera`: `front`/`back` for a phone
    /// with one of each, else the Camera2 id.
    pub value: String,
    pub label: String,
}

/// The chooser's entries, in the phone's order. A second camera on the same
/// side is numbered ("Back camera 2").
pub fn camera_choices(cameras: &[CameraInfo]) -> Vec<CameraChoice> {
    let count = |facing: &str| cameras.iter().filter(|c| c.facing == facing).count();
    let by_facing = cameras.len() <= 2
        && cameras
            .iter()
            .all(|c| matches!(c.facing.as_str(), "front" | "back") && count(&c.facing) == 1);
    cameras
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let nth = cameras[..i].iter().filter(|o| o.facing == c.facing).count() + 1;
            let label = if nth > 1 {
                // Translators: a second or third camera on the same side of
                // the phone: {camera} is "Back camera", {n} its number
                // ("Back camera 2").
                gettext_f(
                    "{camera} {n}",
                    &[("camera", &facing_label(&c.facing)), ("n", &nth)],
                )
            } else {
                facing_label(&c.facing)
            };
            CameraChoice {
                value: if by_facing {
                    c.facing.clone()
                } else {
                    c.id.clone()
                },
                label,
            }
        })
        .collect()
}

/// Index of the camera a `camera` setting (`front`, `back` or an id) means.
pub fn selected_camera_index(cameras: &[CameraInfo], setting: &str) -> Option<usize> {
    cameras
        .iter()
        .position(|c| c.id == setting)
        .or_else(|| cameras.iter().position(|c| c.facing == setting))
        .or(if cameras.is_empty() { None } else { Some(0) })
}

/// The camera the settings select.
pub fn selected_camera<'a>(
    cameras: &'a [CameraInfo],
    settings: &WebcamSettings,
) -> Option<&'a CameraInfo> {
    selected_camera_index(cameras, &settings.camera).map(|i| &cameras[i])
}

/// The rotation after one quarter turn.
pub fn rotated(rotation: u32, clockwise: bool) -> u32 {
    let r = rotation / 90 % 4;
    (if clockwise { r + 1 } else { r + 3 }) % 4 * 90
}

pub fn rotation_label(rotation: u32) -> String {
    // Translators: how the picture of the phone's camera is rotated.
    match rotation / 90 % 4 {
        1 => gettext("Turned a quarter clockwise"),
        2 => gettext("Upside down"),
        3 => gettext("Turned a quarter anticlockwise"),
        _ => gettext("Not rotated"),
    }
}

/// "2.5×".
pub fn zoom_label(zoom: f64) -> String {
    format!("{:.1}×", zoom.max(1.0))
}

/// The secondary line while streaming: which camera, what the phone sends,
/// what call apps get.
pub fn webcam_info_text(info: &WebcamInfo, device: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !info.facing.is_empty() || !info.camera.is_empty() {
        parts.push(facing_label(&info.facing));
    }
    if info.width > 0 && info.height > 0 {
        let (w, h, fps) = (info.width, info.height, info.fps);
        parts.push(if fps > 0 {
            // Translators: the video the phone's camera sends: {width} and
            // {height} in pixels, {fps} pictures per second.
            gettext_f(
                "{width} × {height} at {fps} fps from the phone",
                &[("width", &w), ("height", &h), ("fps", &fps)],
            )
        } else {
            // Translators: the video the phone's camera sends: {width} and
            // {height} in pixels.
            gettext_f(
                "{width} × {height} from the phone",
                &[("width", &w), ("height", &h)],
            )
        });
    }
    if info.out_width > 0 && info.out_height > 0 {
        let (w, h, fps) = (info.out_width, info.out_height, info.out_fps);
        parts.push(if fps > 0 {
            // Translators: the video that video call apps on the computer
            // get: {width} and {height} in pixels, {fps} pictures per second.
            gettext_f(
                "{width} × {height} at {fps} fps for call apps",
                &[("width", &w), ("height", &h), ("fps", &fps)],
            )
        } else {
            // Translators: the video that video call apps on the computer
            // get: {width} and {height} in pixels.
            gettext_f(
                "{width} × {height} for call apps",
                &[("width", &w), ("height", &h)],
            )
        });
    }
    if !device.is_empty() {
        parts.push(device.to_owned());
    }
    if !info.decoder.is_empty() {
        // Translators: {name} is the technical name of the video decoder in use.
        parts.push(gettext_f("decoder {name}", &[("name", &info.decoder)]));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam(id: &str, facing: &str) -> CameraInfo {
        CameraInfo {
            id: id.into(),
            facing: facing.into(),
            max_zoom: 1.0,
            ..Default::default()
        }
    }

    fn setup(state: WebcamSetupState) -> WebcamSetup {
        WebcamSetup {
            state,
            ..Default::default()
        }
    }

    fn phone() -> DeviceSnapshot {
        DeviceSnapshot {
            enhanced_state: EnhancedState::Ready,
            enhanced_abilities: vec!["mirror.main".into(), ABILITY_CAMERA.into()],
            ..Default::default()
        }
    }

    #[test]
    fn states_round_trip() {
        for s in WebcamSetupState::ALL {
            assert_eq!(WebcamSetupState::parse(s.as_str()), s);
        }
        for s in WebcamState::ALL {
            assert_eq!(WebcamState::parse(s.as_str()), s);
        }
        // A daemon without Milestone 4.3 has no such property.
        assert_eq!(WebcamSetupState::parse(""), WebcamSetupState::Unknown);
        assert_eq!(WebcamState::parse("nonsense"), WebcamState::Off);
        assert_eq!(WebcamSetupAction::Load.as_str(), "load");
        assert_eq!(WebcamSetupAction::Persist.as_str(), "persist");
        assert_eq!(WebcamSetupAction::Remove.as_str(), "remove");
    }

    #[test]
    fn section_needs_the_camera_ability_and_a_new_daemon() {
        let ready = setup(WebcamSetupState::Ready);
        assert!(webcam_visible(&phone(), &ready));
        assert!(webcam_visible(
            &phone(),
            &setup(WebcamSetupState::NotInstalled)
        ));
        assert!(!webcam_visible(&phone(), &setup(WebcamSetupState::Unknown)));
        let mut d = phone();
        d.enhanced_abilities = vec!["mirror.main".into()];
        assert!(!webcam_visible(&d, &ready));
        // Still shown while the helper restarts, so it can be switched off.
        d.webcam = true;
        d.enhanced_state = EnhancedState::Starting;
        assert!(webcam_visible(&d, &ready));
    }

    #[test]
    fn switch_text_follows_state_and_detail() {
        let ready = setup(WebcamSetupState::Ready);
        let mut d = phone();
        assert!(webcam_text(&d, &ready).starts_with("Video call apps"));
        d.webcam = true;
        assert_eq!(webcam_text(&d, &ready), "Starting…");
        assert_eq!(
            webcam_text(&d, &setup(WebcamSetupState::NotLoaded)),
            "Set up the virtual camera first."
        );
        d.webcam_detail = "The camera is in use on the phone".into();
        assert_eq!(webcam_text(&d, &ready), "The camera is in use on the phone");
        d.webcam_detail.clear();
        d.webcam_state = WebcamState::Streaming;
        assert!(webcam_text(&d, &ready).contains(CAMERA_LABEL));
        d.webcam_state = WebcamState::Error;
        d.webcam_detail = "camera_disabled".into();
        assert_eq!(
            webcam_text(&d, &ready),
            "The phone's camera could not be started. (camera_disabled)"
        );
        d.webcam_state = WebcamState::Unsupported;
        d.webcam_detail.clear();
        assert_eq!(
            webcam_text(&d, &ready),
            "This phone's camera cannot be used as a webcam."
        );
    }

    #[test]
    fn set_up_view_per_state() {
        use tether_distro::Family;
        let missing = setup(WebcamSetupState::NotInstalled);
        let v = setup_view_for(&missing, Family::Debian);
        assert!(v.show_command && !v.can_set_up);
        assert_eq!(v.boot, BootChoice::Hidden);
        assert!(v.description.ends_with("then check again."));
        // Fedora and Arch add what the command alone does not say.
        let v = setup_view_for(&missing, Family::Fedora);
        assert!(v.show_command && v.description.contains("RPM Fusion"));
        let v = setup_view_for(&missing, Family::Arch);
        assert!(v.show_command && v.description.contains("linux-headers"));
        // No command to copy where the package manager is not known.
        let v = setup_view_for(&missing, Family::Other);
        assert!(!v.show_command && !v.can_set_up);
        assert!(v
            .description
            .contains("your distribution's package manager"));

        for s in [WebcamSetupState::NotLoaded, WebcamSetupState::NoDevice] {
            let v = setup_view(&setup(s));
            assert!(v.can_set_up && !v.show_command);
            assert_eq!(v.boot, BootChoice::Choose);
        }

        let mut ready = setup(WebcamSetupState::Ready);
        ready.device = "/dev/video42".into();
        let v = setup_view(&ready);
        assert!(!v.can_set_up);
        assert!(v.description.contains("/dev/video42"));
        assert_eq!(v.boot, BootChoice::Enable);
        ready.persistent = true;
        assert_eq!(setup_view(&ready).boot, BootChoice::Disable);
        assert!(setup_summary(&ready).contains("every start"));

        let v = setup_view(&setup(WebcamSetupState::Unsupported));
        assert!(!v.can_set_up && !v.show_command);
        assert_eq!(v.boot, BootChoice::Hidden);

        // Boot files left behind while the module is gone can still be removed.
        let mut broken = setup(WebcamSetupState::NotInstalled);
        broken.persistent = true;
        assert_eq!(setup_view(&broken).boot, BootChoice::Disable);
    }

    #[test]
    fn set_up_action_follows_the_choice() {
        let s = setup(WebcamSetupState::NotLoaded);
        assert_eq!(set_up_action(&s, false), WebcamSetupAction::Load);
        assert_eq!(set_up_action(&s, true), WebcamSetupAction::Persist);
        let mut s = s;
        s.persistent = true;
        assert_eq!(set_up_action(&s, false), WebcamSetupAction::Persist);
    }

    #[test]
    fn cancelled_is_not_a_failure() {
        assert!(is_cancelled(&BackendError::Daemon("cancelled".into())));
        assert!(is_cancelled(&BackendError::Daemon(" Cancelled ".into())));
        assert!(!is_cancelled(&BackendError::Daemon(
            "modprobe: FATAL".into()
        )));
        assert!(!is_cancelled(&BackendError::Unavailable));
    }

    #[test]
    fn two_cameras_are_chosen_by_side() {
        let cams = [cam("0", "back"), cam("1", "front")];
        let choices = camera_choices(&cams);
        assert_eq!(
            choices,
            [
                CameraChoice {
                    value: "back".into(),
                    label: "Back camera".into()
                },
                CameraChoice {
                    value: "front".into(),
                    label: "Front camera".into()
                },
            ]
        );
        assert_eq!(selected_camera_index(&cams, "front"), Some(1));
        assert_eq!(selected_camera_index(&cams, "back"), Some(0));
        assert_eq!(selected_camera_index(&cams, "1"), Some(1));
        // An id the phone no longer has falls back to the first camera.
        assert_eq!(selected_camera_index(&cams, "7"), Some(0));
        assert_eq!(selected_camera_index(&[], "back"), None);
    }

    #[test]
    fn more_cameras_are_listed_by_id() {
        let cams = [
            cam("0", "back"),
            cam("1", "front"),
            cam("2", "back"),
            cam("3", "external"),
        ];
        let choices = camera_choices(&cams);
        let labels: Vec<&str> = choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Back camera",
                "Front camera",
                "Back camera 2",
                "External camera"
            ]
        );
        let values: Vec<&str> = choices.iter().map(|c| c.value.as_str()).collect();
        assert_eq!(values, ["0", "1", "2", "3"]);
        assert_eq!(selected_camera_index(&cams, "2"), Some(2));
        // `back` means the first back camera.
        assert_eq!(selected_camera_index(&cams, "back"), Some(0));
        // Two cameras on the same side cannot be told apart by side.
        let twins = [cam("0", "back"), cam("2", "back")];
        assert_eq!(camera_choices(&twins)[1].value, "2");
    }

    #[test]
    fn rotation_steps_and_labels() {
        assert_eq!(rotated(0, true), 90);
        assert_eq!(rotated(270, true), 0);
        assert_eq!(rotated(0, false), 270);
        assert_eq!(rotated(180, false), 90);
        assert_eq!(rotation_label(0), "Not rotated");
        assert_eq!(rotation_label(180), "Upside down");
        assert_eq!(zoom_label(2.54), "2.5×");
        assert_eq!(zoom_label(0.0), "1.0×");
    }

    #[test]
    fn info_line_lists_what_is_known() {
        let info = WebcamInfo {
            camera: "0".into(),
            facing: "back".into(),
            width: 1920,
            height: 1080,
            fps: 30,
            out_width: 1280,
            out_height: 720,
            out_fps: 30,
            decoder: "avdec_h264".into(),
        };
        assert_eq!(
            webcam_info_text(&info, "/dev/video42"),
            "Back camera · 1920 × 1080 at 30 fps from the phone · 1280 × 720 at 30 fps for \
             call apps · /dev/video42 · decoder avdec_h264"
        );
        assert_eq!(webcam_info_text(&WebcamInfo::default(), ""), "");
    }

    #[test]
    fn default_settings_match_the_documented_defaults() {
        let s = WebcamSettings::default();
        assert_eq!(s.camera, "back");
        assert_eq!(s.rotation, 0);
        assert!(!s.flip && !s.torch);
        assert!((s.zoom - 1.0).abs() < f64::EPSILON);
        assert!(WebcamConfig::default().is_empty());
        assert!(!WebcamConfig {
            flip: Some(true),
            ..Default::default()
        }
        .is_empty());
    }
}
