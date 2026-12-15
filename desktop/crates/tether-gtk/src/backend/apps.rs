// SPDX-License-Identifier: GPL-3.0-or-later
//! Typed forms of the Milestone 4.2 D-Bus surface ("M4.2 members of
//! `org.tether.Device1`" in `docs/reference/dbus-api.md`): the app list, app-window
//! sizes and phone audio, plus the pure helpers around them (launcher
//! ordering and search, virtual-display sizes, phone-audio wording).
//! GTK-free so it can be unit tested.

use super::{DeviceSnapshot, EnhancedState};
use crate::i18n::{gettext, pgettext};

/// One entry of `GetApps()`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppInfo {
    pub package: String,
    pub label: String,
    /// Cached PNG path, empty until fetched.
    pub icon: String,
    /// Preinstalled.
    pub system: bool,
}

impl AppInfo {
    /// Label, or the package name when the phone sent none.
    pub fn title(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.package
        } else {
            &self.label
        }
    }
}

/// Is `package` an Android package name (`[A-Za-z0-9_]` segments joined by
/// dots)? Anything else is refused before it reaches a command line or a
/// file name.
pub fn valid_package(package: &str) -> bool {
    !package.is_empty()
        && package.len() <= 255
        && package.split('.').all(|seg| {
            !seg.is_empty() && seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// How many recently opened apps are remembered per device.
pub const RECENTS_MAX: usize = 8;

/// Put `package` at the front of a recents list.
pub fn push_recent(recents: &mut Vec<String>, package: &str) {
    recents.retain(|p| p != package);
    recents.insert(0, package.to_owned());
    recents.truncate(RECENTS_MAX);
}

/// The launcher's order: pinned apps, then recently opened ones (most recent
/// first), then the rest by label; system apps after user apps within the
/// rest. `query` filters by label or package (case-insensitive); system apps
/// that are neither pinned nor recent are left out unless `show_system` is on
/// or a search is running.
pub fn launcher_order<'a>(
    apps: &'a [AppInfo],
    query: &str,
    show_system: bool,
    pinned: &[String],
    recents: &[String],
) -> Vec<&'a AppInfo> {
    let query = query.trim().to_lowercase();
    let rank = |a: &AppInfo| -> (u8, usize) {
        if pinned.contains(&a.package) {
            (0, 0)
        } else if let Some(pos) = recents.iter().position(|p| *p == a.package) {
            (1, pos)
        } else if !a.system {
            (2, 0)
        } else {
            (3, 0)
        }
    };
    let mut out: Vec<&AppInfo> = apps
        .iter()
        .filter(|a| {
            if query.is_empty() {
                show_system || !a.system || rank(a).0 < 2
            } else {
                a.title().to_lowercase().contains(&query)
                    || a.package.to_lowercase().contains(&query)
            }
        })
        .collect();
    out.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.title().to_lowercase().cmp(&b.title().to_lowercase()))
            .then_with(|| a.package.cmp(&b.package))
    });
    out
}

// --- App window sizes -----------------------------------------------------------

/// Smallest and largest side of an app's virtual display, in pixels.
pub const DISPLAY_MIN: u32 = 320;
pub const DISPLAY_MAX: u32 = 3840;

/// Window size presets (content size in logical pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SizePreset {
    #[default]
    Phone,
    Tablet,
    Wide,
}

impl SizePreset {
    pub const ALL: [Self; 3] = [Self::Phone, Self::Tablet, Self::Wide];

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "phone" => Some(Self::Phone),
            "tablet" => Some(Self::Tablet),
            "wide" => Some(Self::Wide),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Phone => "phone",
            Self::Tablet => "tablet",
            Self::Wide => "wide",
        }
    }

    pub fn label(self) -> String {
        match self {
            // Translators: a window size for a phone app: as narrow as a phone.
            Self::Phone => pgettext("window size", "Phone"),
            // Translators: a window size for a phone app: like a tablet.
            Self::Tablet => pgettext("window size", "Tablet"),
            // Translators: a window size for a phone app: wide, like a monitor.
            Self::Wide => pgettext("window size", "Wide"),
        }
    }

    /// Content size in logical pixels.
    pub fn size(self) -> (i32, i32) {
        match self {
            Self::Phone => (450, 800),
            Self::Tablet => (960, 720),
            Self::Wide => (1280, 720),
        }
    }
}

/// The virtual display for a window whose video area is `w` x `h` logical
/// pixels on a monitor with `scale`: device pixels, clamped, even.
pub fn display_size(w: i32, h: i32, scale: i32) -> (u32, u32) {
    let scale = scale.clamp(1, 4) as i64;
    let side = |v: i32| -> u32 {
        let px = (i64::from(v.max(0)) * scale).clamp(i64::from(DISPLAY_MIN), i64::from(DISPLAY_MAX))
            as u32;
        px & !1
    };
    (side(w), side(h))
}

/// Density for that display: one Android dp per logical desktop pixel, so
/// text in the app is about as large as text on the desktop.
pub fn display_dpi(scale: i32) -> u32 {
    160 * scale.clamp(1, 4) as u32
}

/// Largest content size (logical pixels) an app window may take on a monitor
/// of `monitor_w` x `monitor_h`, leaving room for panels and the header bar.
pub fn clamp_content_size(w: i32, h: i32, monitor_w: i32, monitor_h: i32) -> (i32, i32) {
    let max_w = ((f64::from(monitor_w) * 0.95) as i32).max(DISPLAY_MIN as i32);
    let max_h = ((f64::from(monitor_h) * 0.85) as i32).max(DISPLAY_MIN as i32);
    (
        w.clamp(DISPLAY_MIN as i32, max_w),
        h.clamp(DISPLAY_MIN as i32, max_h),
    )
}

/// Why an app cannot be opened in its own window right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppWindowBlock {
    /// The phone screen has not been set up (or adb is missing): offer the
    /// wizard.
    NeedsSetUp,
    /// Set up, but not usable at the moment (offline, starting, error…).
    NotReady,
    /// The helper runs but this phone cannot create extra displays.
    Unsupported,
}

impl AppWindowBlock {
    pub fn text(self) -> String {
        match self {
            Self::NeedsSetUp => {
                gettext("To open apps in their own windows, set up the phone screen first.")
            }
            Self::NotReady => gettext("Apps open in windows once the phone screen is ready again."),
            Self::Unsupported => gettext(
                "This phone cannot show apps in their own windows. They can still be opened \
                 on the phone screen.",
            ),
        }
    }
}

/// Can this device open apps in their own windows? `Ok` when it can.
pub fn app_window_block(d: &DeviceSnapshot) -> Result<(), AppWindowBlock> {
    match d.enhanced_state {
        EnhancedState::Ready => {
            let has = |a: &str| d.enhanced_abilities.iter().any(|x| x == a);
            if has(ABILITY_NEW_DISPLAY) && has(super::enhance::ABILITY_INPUT) {
                Ok(())
            } else {
                Err(AppWindowBlock::Unsupported)
            }
        }
        EnhancedState::Unavailable | EnhancedState::NotSetUp | EnhancedState::Unauthorized => {
            Err(AppWindowBlock::NeedsSetUp)
        }
        _ => Err(AppWindowBlock::NotReady),
    }
}

pub const ABILITY_NEW_DISPLAY: &str = "display.new";
pub const ABILITY_START_APP: &str = "apps.start";

/// Can `StartApp` (open on the phone's own screen) be used?
pub fn can_start_app(d: &DeviceSnapshot) -> bool {
    d.enhanced_state == EnhancedState::Ready
        && d.enhanced_abilities.iter().any(|a| a == ABILITY_START_APP)
}

// --- Phone audio ------------------------------------------------------------------

/// `PhoneAudioState` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum PhoneAudioState {
    #[default]
    Off,
    Starting,
    Playing,
    Unsupported,
    Error,
}

impl PhoneAudioState {
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::Starting,
        Self::Playing,
        Self::Unsupported,
        Self::Error,
    ];

    pub fn parse(s: &str) -> Self {
        match s {
            "starting" => Self::Starting,
            "playing" => Self::Playing,
            "unsupported" => Self::Unsupported,
            "error" => Self::Error,
            _ => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Starting => "starting",
            Self::Playing => "playing",
            Self::Unsupported => "unsupported",
            Self::Error => "error",
        }
    }
}

/// The line under "Play phone audio on this PC".
pub fn phone_audio_text(d: &DeviceSnapshot) -> String {
    let detail = d.phone_audio_detail.trim();
    let with_detail = |text: String| {
        if detail.is_empty() {
            text
        } else {
            format!("{text} ({detail})")
        }
    };
    match d.phone_audio_state {
        // Switched on but not playing: the daemon says why in the detail
        // ("Waiting for…", "Paused while a call is in progress").
        PhoneAudioState::Off | PhoneAudioState::Starting if d.phone_audio && !detail.is_empty() => {
            detail.to_owned()
        }
        PhoneAudioState::Off if d.phone_audio && d.enhanced_state != EnhancedState::Ready => {
            gettext("Starts when the phone screen is ready.")
        }
        PhoneAudioState::Off if d.phone_audio => gettext("Starting…"),
        PhoneAudioState::Off => gettext(
            "Music, videos and games on the phone play through this \
             computer's speakers.",
        ),
        PhoneAudioState::Starting => gettext("Starting…"),
        PhoneAudioState::Playing => match detail {
            "playback_dup" => gettext("Playing here and on the phone."),
            "playback" => gettext(
                "Playing here; the phone itself is silent. A few apps do not allow \
                 their sound to be passed on.",
            ),
            _ => gettext("Playing here; the phone itself is silent."),
        },
        PhoneAudioState::Unsupported => with_detail(gettext(
            "This phone cannot pass its sound on to a computer.",
        )),
        PhoneAudioState::Error => {
            with_detail(gettext("The phone's sound could not be played here."))
        }
    }
}

/// Is the phone-audio switch worth showing for this device?
pub fn phone_audio_visible(d: &DeviceSnapshot) -> bool {
    d.phone_audio
        || d.phone_audio_state != PhoneAudioState::Off
        || (d.enhanced_state == EnhancedState::Ready
            && d.enhanced_abilities.iter().any(|a| a.starts_with("audio.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(package: &str, label: &str, system: bool) -> AppInfo {
        AppInfo {
            package: package.into(),
            label: label.into(),
            icon: String::new(),
            system,
        }
    }

    fn sample() -> Vec<AppInfo> {
        vec![
            app("org.mozilla.firefox", "Firefox", false),
            app("com.android.settings", "Settings", true),
            app("com.spotify.music", "Spotify", false),
            app("com.android.calculator2", "Calculator", true),
            app("org.signal", "signal", false),
            app("com.example.nolabel", "", false),
        ]
    }

    fn packages(v: &[&AppInfo]) -> Vec<String> {
        v.iter().map(|a| a.package.clone()).collect()
    }

    #[test]
    fn package_names() {
        for ok in [
            "com.android.settings",
            "org.tether.android",
            "a.b_c.D9",
            "single",
        ] {
            assert!(valid_package(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "com..x",
            "com.x.",
            "com.x;rm -rf",
            "com/x",
            "com.x y",
            "com.x\n",
            "--flag",
            "com.x%f",
        ] {
            assert!(!valid_package(bad), "{bad:?}");
        }
    }

    #[test]
    fn order_user_apps_by_label_and_hides_system() {
        let apps = sample();
        let got = launcher_order(&apps, "", false, &[], &[]);
        assert_eq!(
            packages(&got),
            [
                "com.example.nolabel",
                "org.mozilla.firefox",
                "org.signal",
                "com.spotify.music"
            ],
            "case-insensitive by label; a missing label sorts by package"
        );
        let got = launcher_order(&apps, "", true, &[], &[]);
        assert_eq!(got.len(), 6);
        assert_eq!(got[4].package, "com.android.calculator2");
        assert_eq!(got[5].package, "com.android.settings");
    }

    #[test]
    fn pinned_and_recent_come_first() {
        let apps = sample();
        let pinned = vec!["com.spotify.music".to_owned()];
        let recents = vec![
            "com.android.settings".to_owned(),
            "org.signal".to_owned(),
            "gone.app".to_owned(),
        ];
        let got = launcher_order(&apps, "", false, &pinned, &recents);
        assert_eq!(
            packages(&got),
            [
                "com.spotify.music",
                // A recent system app shows without the toggle.
                "com.android.settings",
                "org.signal",
                "com.example.nolabel",
                "org.mozilla.firefox",
            ]
        );
    }

    #[test]
    fn search_matches_label_or_package_and_includes_system() {
        let apps = sample();
        assert_eq!(
            packages(&launcher_order(&apps, " SET ", false, &[], &[])),
            ["com.android.settings"]
        );
        assert_eq!(
            packages(&launcher_order(&apps, "mozilla", false, &[], &[])),
            ["org.mozilla.firefox"]
        );
        assert!(launcher_order(&apps, "zzz", true, &[], &[]).is_empty());
        assert!(launcher_order(&[], "", true, &[], &[]).is_empty());
    }

    #[test]
    fn recents_list() {
        let mut r = vec!["a".to_owned(), "b".to_owned()];
        push_recent(&mut r, "b");
        assert_eq!(r, ["b", "a"]);
        for i in 0..20 {
            push_recent(&mut r, &format!("p{i}"));
        }
        assert_eq!(r.len(), RECENTS_MAX);
        assert_eq!(r[0], "p19");
    }

    #[test]
    fn display_sizes() {
        assert_eq!(display_size(450, 800, 1), (450, 800));
        assert_eq!(display_size(451, 801, 1), (450, 800), "even");
        assert_eq!(display_size(450, 800, 2), (900, 1600));
        assert_eq!(display_size(10, 100_000, 1), (DISPLAY_MIN, DISPLAY_MAX));
        assert_eq!(display_size(-5, 0, 0), (DISPLAY_MIN, DISPLAY_MIN));
        assert_eq!(display_dpi(1), 160);
        assert_eq!(display_dpi(2), 320);
        assert_eq!(display_dpi(0), 160);
        for p in SizePreset::ALL {
            assert_eq!(SizePreset::parse(p.as_str()), Some(p));
            let (w, h) = p.size();
            assert_eq!(display_size(w, h, 1), (w as u32, h as u32));
        }
        assert_eq!(SizePreset::parse("huge"), None);
        assert_eq!(clamp_content_size(1280, 720, 1920, 1080), (1280, 720));
        assert_eq!(clamp_content_size(4000, 4000, 1920, 1080), (1824, 918));
        assert_eq!(clamp_content_size(10, 10, 1920, 1080), (320, 320));
    }

    fn phone(state: EnhancedState, abilities: &[&str]) -> DeviceSnapshot {
        DeviceSnapshot {
            enhanced_state: state,
            enhanced_abilities: abilities.iter().map(|a| (*a).to_owned()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn app_window_gating() {
        let ready = phone(
            EnhancedState::Ready,
            &["mirror.main", "mirror.input", "display.new", "apps.start"],
        );
        assert_eq!(app_window_block(&ready), Ok(()));
        assert!(can_start_app(&ready));
        let old = phone(EnhancedState::Ready, &["mirror.main", "mirror.input"]);
        assert_eq!(app_window_block(&old), Err(AppWindowBlock::Unsupported));
        assert!(!can_start_app(&old));
        let no_input = phone(EnhancedState::Ready, &["display.new"]);
        assert_eq!(
            app_window_block(&no_input),
            Err(AppWindowBlock::Unsupported)
        );
        for s in [
            EnhancedState::NotSetUp,
            EnhancedState::Unavailable,
            EnhancedState::Unauthorized,
        ] {
            assert_eq!(
                app_window_block(&phone(s, &[])),
                Err(AppWindowBlock::NeedsSetUp)
            );
        }
        for s in [
            EnhancedState::Starting,
            EnhancedState::Offline,
            EnhancedState::DebuggingOff,
            EnhancedState::Error,
        ] {
            let d = phone(s, &["display.new", "apps.start"]);
            assert_eq!(app_window_block(&d), Err(AppWindowBlock::NotReady));
            assert!(!can_start_app(&d));
        }
        for b in [
            AppWindowBlock::NeedsSetUp,
            AppWindowBlock::NotReady,
            AppWindowBlock::Unsupported,
        ] {
            assert!(!b.text().is_empty());
        }
    }

    #[test]
    fn phone_audio_wording() {
        for s in PhoneAudioState::ALL {
            assert_eq!(PhoneAudioState::parse(s.as_str()), s);
        }
        assert_eq!(PhoneAudioState::parse(""), PhoneAudioState::Off);
        let mut d = phone(EnhancedState::Ready, &["audio.output"]);
        assert!(phone_audio_visible(&d));
        assert!(phone_audio_text(&d).contains("speakers"));
        d.phone_audio = true;
        assert_eq!(phone_audio_text(&d), "Starting…");
        d.phone_audio_state = PhoneAudioState::Playing;
        d.phone_audio_detail = "output".into();
        assert!(phone_audio_text(&d).contains("silent"));
        d.phone_audio_detail = "playback_dup".into();
        assert!(phone_audio_text(&d).contains("and on the phone"));
        d.phone_audio_detail = "playback".into();
        assert!(phone_audio_text(&d).contains("A few apps"));
        d.phone_audio_state = PhoneAudioState::Error;
        d.phone_audio_detail = "capture_error".into();
        assert!(phone_audio_text(&d).ends_with("(capture_error)"));
        d.phone_audio_state = PhoneAudioState::Unsupported;
        d.phone_audio_detail.clear();
        assert!(phone_audio_text(&d).contains("cannot"));
        // Switched on but paused: the daemon's reason is shown as it is.
        let mut paused = phone(EnhancedState::Ready, &["audio.output"]);
        paused.phone_audio = true;
        paused.phone_audio_detail = "Paused while a call is in progress".into();
        assert_eq!(
            phone_audio_text(&paused),
            "Paused while a call is in progress"
        );
        paused.phone_audio = false;
        assert!(phone_audio_text(&paused).contains("speakers"));
        // Requested while the helper is away.
        let mut away = phone(EnhancedState::Offline, &[]);
        away.phone_audio = true;
        assert!(phone_audio_text(&away).contains("ready"));
        assert!(phone_audio_visible(&away));
        // Nothing to offer: no audio ability, not requested.
        assert!(!phone_audio_visible(&phone(
            EnhancedState::Ready,
            &["mirror.main"]
        )));
        assert!(!phone_audio_visible(&phone(EnhancedState::NotSetUp, &[])));
    }
}
