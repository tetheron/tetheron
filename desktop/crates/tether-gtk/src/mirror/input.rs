// SPDX-License-Identifier: GPL-3.0-or-later
//! Pure input mapping for the mirror window (research note section D):
//! widget coordinates → frame pixels through the letterbox, GDK keyvals →
//! Android key codes, modifier state → Android meta state, scroll deltas,
//! window shortcuts, and builders for the `InputEvent` messages.
//!
//! Nothing here touches a widget, so it is all unit tested.

use gtk::gdk;
use tether_proto::v1::{
    input_event, InputAction, InputEvent, InputKey, InputPaste, InputScroll, InputText, InputTouch,
};

// android.view.KeyEvent constants.
pub const KEYCODE_HOME: u32 = 3;
pub const KEYCODE_BACK: u32 = 4;
pub const KEYCODE_VOLUME_UP: u32 = 24;
pub const KEYCODE_VOLUME_DOWN: u32 = 25;
pub const KEYCODE_POWER: u32 = 26;
pub const KEYCODE_MENU: u32 = 82;
pub const KEYCODE_APP_SWITCH: u32 = 187;

pub const META_SHIFT_ON: u32 = 0x1;
pub const META_ALT_ON: u32 = 0x2;
pub const META_CTRL_ON: u32 = 0x1000;
pub const META_META_ON: u32 = 0x10000;

/// Pixels of smooth scrolling that count as one wheel notch.
pub const SCROLL_PIXELS_PER_UNIT: f64 = 50.0;

/// Where the video sits inside the widget (`content-fit = contain`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Letterbox {
    /// Widget pixels per frame pixel.
    pub scale: f64,
    pub offset_x: f64,
    pub offset_y: f64,
    pub frame_w: u32,
    pub frame_h: u32,
}

impl Letterbox {
    /// `None` while there is no frame or the widget has no size.
    pub fn new(widget_w: f64, widget_h: f64, frame_w: u32, frame_h: u32) -> Option<Self> {
        if widget_w <= 0.0 || widget_h <= 0.0 || frame_w == 0 || frame_h == 0 {
            return None;
        }
        let (fw, fh) = (f64::from(frame_w), f64::from(frame_h));
        let scale = (widget_w / fw).min(widget_h / fh);
        Some(Self {
            scale,
            offset_x: (widget_w - fw * scale) / 2.0,
            offset_y: (widget_h - fh * scale) / 2.0,
            frame_w,
            frame_h,
        })
    }

    fn unclamped(&self, x: f64, y: f64) -> (f64, f64) {
        (
            (x - self.offset_x) / self.scale,
            (y - self.offset_y) / self.scale,
        )
    }

    /// Frame coordinates of a widget point, `None` in the bars. Use for
    /// presses: a touch must start on the picture.
    pub fn map(&self, x: f64, y: f64) -> Option<(f32, f32)> {
        let (fx, fy) = self.unclamped(x, y);
        let inside =
            fx >= 0.0 && fy >= 0.0 && fx < f64::from(self.frame_w) && fy < f64::from(self.frame_h);
        inside.then_some((fx as f32, fy as f32))
    }

    /// Frame coordinates clamped to the frame. Use for moves and releases of
    /// a drag that started on the picture.
    pub fn map_clamped(&self, x: f64, y: f64) -> (f32, f32) {
        let (fx, fy) = self.unclamped(x, y);
        (
            fx.clamp(0.0, f64::from(self.frame_w - 1)) as f32,
            fy.clamp(0.0, f64::from(self.frame_h - 1)) as f32,
        )
    }
}

/// Window size (content only) that shows a frame without bars, at most
/// `max_w` x `max_h`, never upscaled beyond the frame itself.
pub fn fit_size(frame_w: u32, frame_h: u32, max_w: i32, max_h: i32) -> (i32, i32) {
    if frame_w == 0 || frame_h == 0 || max_w <= 0 || max_h <= 0 {
        return (360, 640);
    }
    let (fw, fh) = (f64::from(frame_w), f64::from(frame_h));
    let scale = (f64::from(max_w) / fw).min(f64::from(max_h) / fh).min(1.0);
    (
        ((fw * scale).round() as i32).max(1),
        ((fh * scale).round() as i32).max(1),
    )
}

/// Android meta state for a GDK modifier mask.
pub fn meta_state(state: gdk::ModifierType) -> u32 {
    let mut meta = 0;
    if state.contains(gdk::ModifierType::SHIFT_MASK) {
        meta |= META_SHIFT_ON;
    }
    if state.contains(gdk::ModifierType::ALT_MASK) {
        meta |= META_ALT_ON;
    }
    if state.contains(gdk::ModifierType::CONTROL_MASK) {
        meta |= META_CTRL_ON;
    }
    if state.contains(gdk::ModifierType::SUPER_MASK) {
        meta |= META_META_ON;
    }
    meta
}

/// Android key code for a GDK keyval, `None` when the key has no equivalent
/// (it can then only travel as committed text).
pub fn android_keycode(key: gdk::Key) -> Option<u32> {
    use gdk::Key;
    // Letters carry Shift in the meta state, not in the key code.
    let lower = key.to_lower();
    if let Some(c) = lower.to_unicode() {
        match c {
            'a'..='z' => return Some(29 + (c as u32 - 'a' as u32)),
            '0'..='9' => return Some(7 + (c as u32 - '0' as u32)),
            ' ' => return Some(62),
            ',' => return Some(55),
            '.' => return Some(56),
            '`' => return Some(68),
            '-' => return Some(69),
            '=' => return Some(70),
            '[' => return Some(71),
            ']' => return Some(72),
            '\\' => return Some(73),
            ';' => return Some(74),
            '\'' => return Some(75),
            '/' => return Some(76),
            _ => {}
        }
    }
    let code = match key {
        Key::Return | Key::KP_Enter | Key::ISO_Enter => 66,
        Key::BackSpace => 67,
        Key::Delete | Key::KP_Delete => 112,
        Key::Tab | Key::ISO_Left_Tab | Key::KP_Tab => 61,
        Key::Escape => 111,
        Key::Up | Key::KP_Up => 19,
        Key::Down | Key::KP_Down => 20,
        Key::Left | Key::KP_Left => 21,
        Key::Right | Key::KP_Right => 22,
        Key::Home | Key::KP_Home => 122,
        Key::End | Key::KP_End => 123,
        Key::Page_Up | Key::KP_Page_Up => 92,
        Key::Page_Down | Key::KP_Page_Down => 93,
        Key::Insert | Key::KP_Insert => 124,
        Key::F1 => 131,
        Key::F2 => 132,
        Key::F3 => 133,
        Key::F4 => 134,
        Key::F5 => 135,
        Key::F6 => 136,
        Key::F7 => 137,
        Key::F8 => 138,
        Key::F9 => 139,
        Key::F10 => 140,
        Key::F11 => 141,
        Key::F12 => 142,
        Key::Shift_L => 59,
        Key::Shift_R => 60,
        Key::Control_L => 113,
        Key::Control_R => 114,
        Key::Alt_L => 57,
        Key::Alt_R | Key::ISO_Level3_Shift => 58,
        Key::Super_L | Key::Meta_L => 117,
        Key::Super_R | Key::Meta_R => 118,
        Key::Menu => KEYCODE_MENU,
        Key::Caps_Lock => 115,
        Key::AudioRaiseVolume => KEYCODE_VOLUME_UP,
        Key::AudioLowerVolume => KEYCODE_VOLUME_DOWN,
        Key::AudioMute => 164,
        Key::AudioPlay | Key::AudioPause => 85,
        Key::AudioStop => 86,
        Key::AudioNext => 87,
        Key::AudioPrev => 88,
        Key::Back => KEYCODE_BACK,
        Key::HomePage => KEYCODE_HOME,
        _ => return None,
    };
    Some(code)
}

/// Does this key produce a character (so it should travel as committed text
/// when no Ctrl/Alt/Super is held)?
pub fn is_text_key(key: gdk::Key) -> bool {
    key.to_unicode().is_some_and(|c| !c.is_control())
}

/// What the window does with a key press before anything goes to the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    /// Set the phone clipboard to the desktop clipboard and paste (Ctrl+V).
    Paste,
    /// Type the desktop clipboard as text (Ctrl+Shift+V).
    TypeClipboard,
    Fullscreen,
    /// Send this Android key (down and up).
    Key(u32),
    ToggleScreenOff,
    FitWindow,
}

/// Window shortcuts. Left Alt is the modifier for phone navigation (Super
/// belongs to the desktop shell); every action also has a button or menu
/// entry.
pub fn shortcut(key: gdk::Key, state: gdk::ModifierType) -> Option<Shortcut> {
    use gdk::Key;
    let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
    let alt = state.contains(gdk::ModifierType::ALT_MASK);
    let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
    let sup = state.contains(gdk::ModifierType::SUPER_MASK);
    if sup {
        return None;
    }
    let lower = key.to_lower();
    if key == Key::F11 && !ctrl && !alt {
        return Some(Shortcut::Fullscreen);
    }
    if ctrl && !alt && lower == Key::v {
        return Some(if shift {
            Shortcut::TypeClipboard
        } else {
            Shortcut::Paste
        });
    }
    if alt && !ctrl {
        return match lower {
            Key::h => Some(Shortcut::Key(KEYCODE_HOME)),
            Key::b | Key::BackSpace => Some(Shortcut::Key(KEYCODE_BACK)),
            Key::s => Some(Shortcut::Key(KEYCODE_APP_SWITCH)),
            Key::m => Some(Shortcut::Key(KEYCODE_MENU)),
            Key::p => Some(Shortcut::Key(KEYCODE_POWER)),
            Key::Up => Some(Shortcut::Key(KEYCODE_VOLUME_UP)),
            Key::Down => Some(Shortcut::Key(KEYCODE_VOLUME_DOWN)),
            Key::o => Some(Shortcut::ToggleScreenOff),
            Key::f => Some(Shortcut::Fullscreen),
            Key::w => Some(Shortcut::FitWindow),
            _ => None,
        };
    }
    None
}

/// Keys that make no sense on an app's own display: they belong to the
/// phone's screen (Home, Recents) or to the whole phone (Power).
pub fn allowed_in_app_window(keycode: u32) -> bool {
    !matches!(keycode, KEYCODE_HOME | KEYCODE_APP_SWITCH | KEYCODE_POWER)
}

/// The key that only serves as the window's shortcut modifier (left Alt). It
/// is not forwarded by itself; a chord still carries Alt in its meta state.
pub fn is_shortcut_modifier(key: gdk::Key) -> bool {
    key == gdk::Key::Alt_L
}

/// How a key press that is not a window shortcut and was not consumed by the
/// input method travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRoute {
    /// `InputKey` down now, up on release.
    Key(u32),
    /// Nothing to send (unknown key; text arrives through the input method).
    Ignore,
}

pub fn route_key(key: gdk::Key) -> KeyRoute {
    match android_keycode(key) {
        Some(code) => KeyRoute::Key(code),
        None => KeyRoute::Ignore,
    }
}

/// Should the input method see this key first? Keys with Ctrl/Alt/Super and
/// keys that produce no character go straight to the phone as key events, so
/// shortcuts in Android apps (Ctrl+C, Ctrl+A) and games get real key codes.
pub fn wants_input_method(key: gdk::Key, state: gdk::ModifierType) -> bool {
    let chord = state.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK,
    );
    !chord && is_text_key(key)
}

/// Mouse buttons other than the left one (scrcpy defaults).
pub fn button_keycode(button: u32) -> Option<u32> {
    match button {
        gdk::BUTTON_SECONDARY => Some(KEYCODE_BACK),
        gdk::BUTTON_MIDDLE => Some(KEYCODE_HOME),
        // "Back" / "forward" side buttons.
        8 => Some(KEYCODE_BACK),
        9 => Some(KEYCODE_APP_SWITCH),
        _ => None,
    }
}

/// GDK scroll deltas → Android `(hscroll, vscroll)`: positive = right / up,
/// one wheel notch = 1.0. `pixels` is true for smooth (surface-unit) deltas.
pub fn scroll_amount(dx: f64, dy: f64, pixels: bool) -> (f32, f32) {
    let div = if pixels { SCROLL_PIXELS_PER_UNIT } else { 1.0 };
    ((dx / div) as f32, (-dy / div) as f32)
}

// --- Event builders ------------------------------------------------------------

fn wrap(event: input_event::Event) -> InputEvent {
    InputEvent { event: Some(event) }
}

/// A touchscreen pointer event at frame coordinates.
pub fn touch_event(
    action: InputAction,
    pointer_id: u32,
    pos: (f32, f32),
    frame: (u32, u32),
) -> InputEvent {
    let pressed = matches!(action, InputAction::Down | InputAction::Move);
    wrap(input_event::Event::Touch(InputTouch {
        action: action as i32,
        pointer_id,
        x: pos.0,
        y: pos.1,
        frame_w: frame.0,
        frame_h: frame.1,
        pressure: if pressed { 1.0 } else { 0.0 },
        mouse: false,
        buttons: 0,
    }))
}

pub fn key_event(action: InputAction, keycode: u32, meta_state: u32, repeat: u32) -> InputEvent {
    wrap(input_event::Event::Key(InputKey {
        action: action as i32,
        keycode,
        meta_state,
        repeat,
    }))
}

pub fn scroll_event(pos: (f32, f32), frame: (u32, u32), hscroll: f32, vscroll: f32) -> InputEvent {
    wrap(input_event::Event::Scroll(InputScroll {
        x: pos.0,
        y: pos.1,
        frame_w: frame.0,
        frame_h: frame.1,
        hscroll,
        vscroll,
    }))
}

pub fn text_event(text: &str) -> InputEvent {
    wrap(input_event::Event::Text(InputText {
        text: text.to_owned(),
    }))
}

pub fn paste_event(text: &str) -> InputEvent {
    wrap(input_event::Event::Paste(InputPaste {
        text: text.to_owned(),
    }))
}

/// Small ids for touchscreen sequences. Id 0 is the mouse.
#[derive(Debug, Default)]
pub struct PointerIds {
    /// `(sequence key, pointer id)`.
    active: Vec<(usize, u32)>,
}

impl PointerIds {
    /// Most fingers Android tracks.
    pub const MAX: usize = 10;

    /// The id for a sequence, allocating the lowest free one (1..=10).
    pub fn get_or_assign(&mut self, sequence: usize) -> Option<u32> {
        if let Some((_, id)) = self.active.iter().find(|(s, _)| *s == sequence) {
            return Some(*id);
        }
        if self.active.len() >= Self::MAX {
            return None;
        }
        let id =
            (1..=Self::MAX as u32).find(|id| !self.active.iter().any(|(_, used)| used == id))?;
        self.active.push((sequence, id));
        Some(id)
    }

    pub fn get(&self, sequence: usize) -> Option<u32> {
        self.active
            .iter()
            .find(|(s, _)| *s == sequence)
            .map(|(_, id)| *id)
    }

    pub fn release(&mut self, sequence: usize) -> Option<u32> {
        let pos = self.active.iter().position(|(s, _)| *s == sequence)?;
        Some(self.active.remove(pos).1)
    }

    /// Forget everything, returning the ids that were down.
    pub fn clear(&mut self) -> Vec<u32> {
        self.active.drain(..).map(|(_, id)| id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gdk::{Key, ModifierType};

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    #[test]
    fn letterbox_side_bars() {
        // Portrait 1080x2340 frame in a 1000x780 widget: scale 1/3, 360 px
        // wide picture centred, 320 px bars left and right.
        let lb = Letterbox::new(1000.0, 780.0, 1080, 2340).unwrap();
        assert!((lb.scale - 1.0 / 3.0).abs() < 1e-9);
        assert!((lb.offset_x - 320.0).abs() < 1e-9);
        assert!(lb.offset_y.abs() < 1e-9);
        assert!(close(lb.map(320.0, 0.0).unwrap(), (0.0, 0.0)));
        assert!(close(lb.map(500.0, 390.0).unwrap(), (540.0, 1170.0)));
        // In the bars.
        assert_eq!(lb.map(319.0, 100.0), None);
        assert_eq!(lb.map(681.0, 100.0), None);
        assert_eq!(lb.map(100.0, 100.0), None);
        // A drag that leaves the picture is clamped to its edge.
        assert!(close(lb.map_clamped(0.0, 390.0), (0.0, 1170.0)));
        assert!(close(lb.map_clamped(2000.0, 9000.0), (1079.0, 2339.0)));
        assert!(close(lb.map_clamped(500.0, -50.0), (540.0, 0.0)));
    }

    #[test]
    fn letterbox_top_bars_and_exact_fit() {
        // Landscape 2340x1080 frame in a 780x1000 widget: bars above and below.
        let lb = Letterbox::new(780.0, 1000.0, 2340, 1080).unwrap();
        assert!((lb.offset_y - 320.0).abs() < 1e-9);
        assert!(lb.offset_x.abs() < 1e-9);
        assert_eq!(lb.map(100.0, 319.0), None);
        assert!(close(lb.map(390.0, 500.0).unwrap(), (1170.0, 540.0)));
        // Exact fit: no bars, the far corner is just inside.
        let lb = Letterbox::new(360.0, 800.0, 360, 800).unwrap();
        assert!(close(lb.map(0.0, 0.0).unwrap(), (0.0, 0.0)));
        assert!(lb.map(359.9, 799.9).is_some());
        assert_eq!(lb.map(360.0, 800.0), None);
        // Upscaled.
        let lb = Letterbox::new(720.0, 1600.0, 360, 800).unwrap();
        assert!(close(lb.map(360.0, 800.0).unwrap(), (180.0, 400.0)));
    }

    #[test]
    fn letterbox_needs_sizes() {
        assert!(Letterbox::new(0.0, 100.0, 10, 10).is_none());
        assert!(Letterbox::new(100.0, 100.0, 0, 10).is_none());
        assert!(Letterbox::new(100.0, 100.0, 10, 0).is_none());
    }

    #[test]
    fn window_fit() {
        assert_eq!(fit_size(1080, 2340, 1600, 780), (360, 780));
        assert_eq!(fit_size(2340, 1080, 1170, 2000), (1170, 540));
        // Never upscaled.
        assert_eq!(fit_size(360, 800, 4000, 4000), (360, 800));
        assert_eq!(fit_size(0, 0, 100, 100), (360, 640));
    }

    #[test]
    fn keycodes() {
        let table = [
            (Key::Return, 66),
            (Key::KP_Enter, 66),
            (Key::BackSpace, 67),
            (Key::Delete, 112),
            (Key::Tab, 61),
            (Key::ISO_Left_Tab, 61),
            (Key::Escape, 111),
            (Key::space, 62),
            (Key::Up, 19),
            (Key::Down, 20),
            (Key::Left, 21),
            (Key::Right, 22),
            (Key::Home, 122),
            (Key::End, 123),
            (Key::Page_Up, 92),
            (Key::Page_Down, 93),
            (Key::Insert, 124),
            (Key::F1, 131),
            (Key::F12, 142),
            (Key::a, 29),
            (Key::A, 29),
            (Key::z, 54),
            (Key::Z, 54),
            (Key::_0, 7),
            (Key::_9, 16),
            (Key::Shift_L, 59),
            (Key::Shift_R, 60),
            (Key::Control_L, 113),
            (Key::Control_R, 114),
            (Key::Alt_L, 57),
            (Key::Alt_R, 58),
            (Key::Super_L, 117),
            (Key::Super_R, 118),
            (Key::Menu, 82),
            (Key::Caps_Lock, 115),
            (Key::AudioRaiseVolume, 24),
            (Key::AudioLowerVolume, 25),
            (Key::AudioMute, 164),
            (Key::AudioPlay, 85),
            (Key::comma, 55),
            (Key::period, 56),
            (Key::slash, 76),
        ];
        for (key, code) in table {
            assert_eq!(android_keycode(key), Some(code), "{key:?}");
        }
        assert_eq!(android_keycode(Key::eacute), None);
        assert_eq!(android_keycode(Key::dead_acute), None);
        assert_eq!(android_keycode(Key::Print), None);
    }

    #[test]
    fn meta_states() {
        assert_eq!(meta_state(ModifierType::empty()), 0);
        assert_eq!(meta_state(ModifierType::SHIFT_MASK), 0x1);
        assert_eq!(meta_state(ModifierType::ALT_MASK), 0x2);
        assert_eq!(meta_state(ModifierType::CONTROL_MASK), 0x1000);
        assert_eq!(meta_state(ModifierType::SUPER_MASK), 0x10000);
        assert_eq!(
            meta_state(ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK),
            0x1001
        );
        // Lock and button bits do not leak in.
        assert_eq!(
            meta_state(ModifierType::LOCK_MASK | ModifierType::BUTTON1_MASK),
            0
        );
    }

    #[test]
    fn text_or_key() {
        let none = ModifierType::empty();
        // Plain characters go through the input method.
        assert!(wants_input_method(Key::a, none));
        assert!(wants_input_method(Key::A, ModifierType::SHIFT_MASK));
        assert!(wants_input_method(Key::eacute, none));
        assert!(wants_input_method(Key::_5, none));
        // Chords and non-printing keys are key events.
        assert!(!wants_input_method(Key::c, ModifierType::CONTROL_MASK));
        assert!(!wants_input_method(Key::Tab, ModifierType::ALT_MASK));
        assert!(!wants_input_method(Key::Return, none));
        assert!(!wants_input_method(Key::BackSpace, none));
        assert!(!wants_input_method(Key::Left, none));
        assert!(!wants_input_method(Key::F5, none));
        assert!(wants_input_method(Key::space, none));
        assert_eq!(route_key(Key::c), KeyRoute::Key(31));
        assert_eq!(route_key(Key::Return), KeyRoute::Key(66));
        assert_eq!(route_key(Key::dead_grave), KeyRoute::Ignore);
    }

    #[test]
    fn shortcuts() {
        let ctrl = ModifierType::CONTROL_MASK;
        let alt = ModifierType::ALT_MASK;
        let shift = ModifierType::SHIFT_MASK;
        assert_eq!(shortcut(Key::v, ctrl), Some(Shortcut::Paste));
        assert_eq!(
            shortcut(Key::V, ctrl | shift),
            Some(Shortcut::TypeClipboard)
        );
        assert_eq!(shortcut(Key::c, ctrl), None, "Ctrl+C goes to the phone");
        assert_eq!(shortcut(Key::v, ModifierType::empty()), None);
        assert_eq!(
            shortcut(Key::F11, ModifierType::empty()),
            Some(Shortcut::Fullscreen)
        );
        assert_eq!(shortcut(Key::h, alt), Some(Shortcut::Key(KEYCODE_HOME)));
        assert_eq!(shortcut(Key::b, alt), Some(Shortcut::Key(KEYCODE_BACK)));
        assert_eq!(
            shortcut(Key::BackSpace, alt),
            Some(Shortcut::Key(KEYCODE_BACK))
        );
        assert_eq!(
            shortcut(Key::s, alt),
            Some(Shortcut::Key(KEYCODE_APP_SWITCH))
        );
        assert_eq!(
            shortcut(Key::Up, alt),
            Some(Shortcut::Key(KEYCODE_VOLUME_UP))
        );
        assert_eq!(shortcut(Key::o, alt), Some(Shortcut::ToggleScreenOff));
        assert_eq!(shortcut(Key::w, alt), Some(Shortcut::FitWindow));
        assert_eq!(shortcut(Key::Tab, alt), None);
        assert_eq!(shortcut(Key::h, alt | ModifierType::SUPER_MASK), None);
        assert_eq!(shortcut(Key::h, alt | ctrl), None);
    }

    #[test]
    fn app_window_keys_and_shortcut_modifier() {
        assert!(allowed_in_app_window(KEYCODE_BACK));
        assert!(allowed_in_app_window(KEYCODE_VOLUME_UP));
        assert!(allowed_in_app_window(66));
        assert!(!allowed_in_app_window(KEYCODE_HOME));
        assert!(!allowed_in_app_window(KEYCODE_APP_SWITCH));
        assert!(!allowed_in_app_window(KEYCODE_POWER));
        assert!(is_shortcut_modifier(Key::Alt_L));
        // AltGr and the other modifiers still travel.
        assert!(!is_shortcut_modifier(Key::Alt_R));
        assert!(!is_shortcut_modifier(Key::Control_L));
    }

    #[test]
    fn mouse_buttons_and_scroll() {
        assert_eq!(button_keycode(gdk::BUTTON_PRIMARY), None);
        assert_eq!(button_keycode(gdk::BUTTON_SECONDARY), Some(KEYCODE_BACK));
        assert_eq!(button_keycode(gdk::BUTTON_MIDDLE), Some(KEYCODE_HOME));
        assert_eq!(button_keycode(9), Some(KEYCODE_APP_SWITCH));
        // Wheel down one notch (GDK dy = +1) scrolls the content up: Android -1.
        assert_eq!(scroll_amount(0.0, 1.0, false), (0.0, -1.0));
        assert_eq!(scroll_amount(1.0, 0.0, false), (1.0, 0.0));
        assert_eq!(scroll_amount(25.0, -100.0, true), (0.5, 2.0));
    }

    #[test]
    fn event_builders() {
        let e = touch_event(InputAction::Down, 0, (10.0, 20.0), (360, 800));
        let Some(input_event::Event::Touch(t)) = e.event else {
            panic!("touch expected");
        };
        assert_eq!(t.action, InputAction::Down as i32);
        assert_eq!((t.frame_w, t.frame_h), (360, 800));
        assert_eq!(t.pressure, 1.0);
        assert!(!t.mouse);
        let e = touch_event(InputAction::Up, 3, (1.0, 2.0), (360, 800));
        let Some(input_event::Event::Touch(t)) = e.event else {
            panic!("touch expected");
        };
        assert_eq!(t.pressure, 0.0);
        assert_eq!(t.pointer_id, 3);
        let e = key_event(InputAction::Down, KEYCODE_BACK, META_CTRL_ON, 2);
        assert!(matches!(
            e.event,
            Some(input_event::Event::Key(InputKey {
                keycode: 4,
                meta_state: 0x1000,
                repeat: 2,
                ..
            }))
        ));
        assert!(matches!(
            scroll_event((1.0, 2.0), (10, 20), 0.5, -1.0).event,
            Some(input_event::Event::Scroll(InputScroll { frame_h: 20, .. }))
        ));
        assert!(
            matches!(text_event("é").event, Some(input_event::Event::Text(t)) if t.text == "é")
        );
        assert!(
            matches!(paste_event("x").event, Some(input_event::Event::Paste(p)) if p.text == "x")
        );
    }

    #[test]
    fn pointer_ids() {
        let mut ids = PointerIds::default();
        assert_eq!(ids.get_or_assign(0xaaa), Some(1));
        assert_eq!(ids.get_or_assign(0xbbb), Some(2));
        assert_eq!(ids.get_or_assign(0xaaa), Some(1));
        assert_eq!(ids.release(0xaaa), Some(1));
        assert_eq!(ids.get(0xaaa), None);
        // The freed id is reused.
        assert_eq!(ids.get_or_assign(0xccc), Some(1));
        for s in 0..8 {
            assert!(ids.get_or_assign(s).is_some());
        }
        assert_eq!(ids.get_or_assign(0xfff), None, "ten fingers at most");
        assert_eq!(ids.clear().len(), 10);
        assert_eq!(ids.release(0xbbb), None);
    }
}
