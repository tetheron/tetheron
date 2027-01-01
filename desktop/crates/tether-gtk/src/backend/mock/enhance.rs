// SPDX-License-Identifier: GPL-3.0-or-later
//! Mock enhanced tier (Milestone 4): scripted Wireless debugging pairing,
//! `EnhancedState` transitions, grants that can be applied, and a fake phone
//! screen that plays two embedded H.264 clips over a socket pair with the
//! real MIRROR record framing, rotating between portrait and landscape, and
//! decodes the input records the mirror window writes back.
//!
//! Environment knobs: `TETHER_MOCK_ENHANCED=<EnhancedState>` (initial state,
//! default `ready`), `TETHER_MOCK_ADB=missing|too_old` (default `ready`),
//! `TETHER_MOCK_ROTATE=<seconds>` (how often the fake screen rotates,
//! default 9, `0` = never).

use std::os::fd::OwnedFd;
use std::time::Duration;

use tether_proto::v1::InputEvent;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::AbortHandle;
use tracing::{debug, info};

use super::{data, MockBackend, State, PHONE_ID};
use crate::backend::{
    AdbPairingStage, AdbState, AdbTransport, AppInfo, BackendError, BackendEvent, DeviceSnapshot,
    EnhancedState, GrantItem, MirrorConfig, MirrorInfo, MirrorOptions, PhoneAudioState, Result,
};
use crate::mirror::clips;
use crate::mirror::framing::{decode_input, RecordParser, KIND_INPUT};

/// Abilities the fake helper reports.
const ABILITIES: &[&str] = &[
    "mirror.main",
    "mirror.input",
    "mirror.screen_off",
    "clipboard",
    "grants",
    "display.new",
    "apps.start",
    "audio.output",
    "camera",
];

/// The fake phone's launcher: `(package, label, system)`.
const APPS: &[(&str, &str, bool)] = &[
    ("org.mozilla.firefox", "Firefox", false),
    ("com.spotify.music", "Spotify", false),
    ("org.thoughtcrime.securesms", "Signal", false),
    ("com.whatsapp", "WhatsApp", false),
    ("org.telegram.messenger", "Telegram", false),
    ("com.google.android.apps.maps", "Maps", false),
    ("com.google.android.youtube", "YouTube", false),
    ("org.videolan.vlc", "VLC", false),
    ("com.duolingo", "Duolingo", false),
    ("org.fdroid.fdroid", "F-Droid", false),
    ("com.netflix.mediaclient", "Netflix", false),
    ("de.danoeh.antennapod", "AntennaPod", false),
    ("org.wikipedia", "Wikipedia", false),
    ("com.revolut.revolut", "Revolut", false),
    ("net.osmand.plus", "OsmAnd", false),
    ("org.tether.android", "Tetheron", false),
    (
        "com.example.averyveryverylongappname",
        "An app with a remarkably long name",
        false,
    ),
    ("com.sec.android.app.camera", "Camera", true),
    ("com.sec.android.gallery3d", "Gallery", true),
    ("com.android.settings", "Settings", true),
    ("com.sec.android.app.clockpackage", "Clock", true),
    ("com.sec.android.app.popupcalculator", "Calculator", true),
    ("com.samsung.android.dialer", "Phone", true),
    ("com.samsung.android.messaging", "Messages", true),
    ("com.sec.android.app.myfiles", "My Files", true),
    ("com.android.vending", "Play Store", true),
];

/// Control block of one fake mirror, shared between the mock's methods and
/// the task that streams it.
#[derive(Default)]
struct MirrorCtl {
    /// An app mirror (own virtual display) rather than the phone's screen.
    app: bool,
    /// Requested orientation of an app mirror's display.
    landscape: std::sync::atomic::AtomicBool,
    /// Bumped by a resize: the stream restarts with a new `MirrorMeta`.
    resized: std::sync::atomic::AtomicU64,
}

/// The fixed grant list of `shell.proto`, with the initial mock state.
const GRANTS: &[(&str, bool)] = &[
    ("notification_listener", true),
    ("battery_whitelist", true),
    ("runtime_permissions", false),
    ("manage_external_storage", false),
    ("read_logs", false),
    ("system_alert_window", false),
    ("sensitive_notifications", false),
    ("manage_ongoing_calls", false),
    ("write_secure_settings", false),
];

/// This item always fails in the mock, to show how a refusal looks.
const FAILING_GRANT: &str = "sensitive_notifications";

/// Input events remembered for inspection.
const INPUT_LOG_MAX: usize = 256;

/// Mock state of the enhanced tier (lives in [`State`]).
#[derive(Default)]
pub struct EnhanceState {
    grants: Vec<GrantItem>,
    /// Bumped by every `StartAdbPairing` / `CancelAdbPairing`; a running
    /// script stops when it no longer matches.
    pairing_generation: u64,
    pairing_active: bool,
    /// Set by `PairAdbWithCode`: skip the wait for a QR scan.
    code_entered: bool,
    mirrors: Vec<(String, AbortHandle, std::sync::Arc<MirrorCtl>)>,
    apps: Vec<crate::backend::AppInfo>,
    /// Bumped by every `PhoneAudio` write; a pending start checks it.
    audio_generation: u64,
    /// Decoded input events from mirror windows, newest last.
    pub inputs: Vec<InputEvent>,
    next_mirror: u64,
}

fn not_ready() -> BackendError {
    // The daemon's `org.tether.Error.NotReady`.
    BackendError::Daemon("The phone screen is not ready".into())
}

/// Initial daemon/device values (called from `MockBackend::new`).
pub fn init(state: &mut State) {
    let (adb_state, adb_version) = match std::env::var("TETHER_MOCK_ADB").as_deref() {
        Ok("missing") => (AdbState::Missing, ""),
        Ok("too_old") => (AdbState::TooOld, "33.0.3"),
        _ => (AdbState::Ready, "34.0.4"),
    };
    state.info.adb_state = adb_state;
    state.info.adb_version = adb_version.into();
    // `TETHER_MOCK_APPS=empty` gives a phone without launchable apps.
    if std::env::var("TETHER_MOCK_APPS").as_deref() != Ok("empty") {
        let dir = state.dir.join("app-icons");
        let _ = std::fs::create_dir_all(&dir);
        state.enhance.apps = APPS
            .iter()
            .enumerate()
            .map(|(i, (package, label, system))| {
                let path = dir.join(format!("{package}.png"));
                let initial: String = label.chars().take(1).collect();
                // One app without an icon, to show the fallback.
                let has_icon = *package != "org.wikipedia"
                    && data::render_app_icon(&path, &initial, (i as f64 * 47.0) % 360.0);
                AppInfo {
                    package: (*package).into(),
                    label: (*label).into(),
                    icon: if has_icon {
                        path.to_string_lossy().into_owned()
                    } else {
                        String::new()
                    },
                    system: *system,
                }
            })
            .collect();
    }
    state.enhance.grants = GRANTS
        .iter()
        .map(|(name, granted)| GrantItem {
            name: (*name).into(),
            granted: *granted,
            detail: String::new(),
        })
        .collect();
    let initial = if adb_state != AdbState::Ready {
        EnhancedState::Unavailable
    } else {
        match std::env::var("TETHER_MOCK_ENHANCED") {
            Ok(s) => EnhancedState::parse(&s),
            Err(_) => EnhancedState::Ready,
        }
    };
    if let Some(d) = state.phone_mut() {
        apply_state(d, initial, AdbTransport::Wifi);
        if initial == EnhancedState::Error {
            d.enhanced_detail = "The helper exited (code 1)".into();
        }
    }
}

/// Move the phone to `state`, keeping the dependent properties consistent.
fn apply_state(d: &mut DeviceSnapshot, state: EnhancedState, transport: AdbTransport) {
    d.enhanced_state = state;
    d.enhanced_detail.clear();
    let linked = !matches!(state, EnhancedState::Unavailable | EnhancedState::NotSetUp);
    d.adb_serial = if !linked {
        String::new()
    } else if transport == AdbTransport::Usb {
        "R5CX12ABCDE".into()
    } else {
        "adb-R5CX12ABCDE-x1Yz2A._adb-tls-connect._tcp".into()
    };
    d.adb_transport = match state {
        EnhancedState::Starting | EnhancedState::Ready | EnhancedState::Error => transport,
        _ => AdbTransport::None,
    };
    d.enhanced_abilities = if state == EnhancedState::Ready {
        ABILITIES.iter().map(|a| (*a).to_owned()).collect()
    } else {
        Vec::new()
    };
    if state != EnhancedState::Ready {
        d.mirrors.clear();
    }
}

impl MockBackend {
    async fn set_enhanced(&self, state: EnhancedState, transport: AdbTransport) {
        {
            let mut st = self.state.lock().await;
            if state != EnhancedState::Ready {
                for (_, task, _) in st.enhance.mirrors.drain(..) {
                    task.abort();
                }
            }
            if let Some(d) = st.phone_mut() {
                apply_state(d, state, transport);
                if state != EnhancedState::Ready {
                    // Capture only runs while the helper is ready.
                    d.phone_audio_state = PhoneAudioState::Off;
                    d.phone_audio_detail.clear();
                }
            }
        }
        self.emit_device(PHONE_ID).await;
        // The webcam stops with the helper and resumes with it.
        {
            let me = self.clone();
            tokio::spawn(async move { me.webcam_helper_changed().await });
        }
        if state == EnhancedState::Ready {
            // `PhoneAudio` stays requested across helper restarts.
            let wanted = self
                .state
                .lock()
                .await
                .phone()
                .is_some_and(|d| d.phone_audio);
            if wanted {
                let me = self.clone();
                tokio::spawn(async move { me.run_phone_audio().await });
            }
        }
    }

    async fn emit_adb_stage(&self, stage: AdbPairingStage, detail: &str) {
        self.emit(BackendEvent::AdbPairingChanged {
            stage,
            detail: detail.to_owned(),
        })
        .await;
    }

    /// Helper launch: `starting`, then `ready` after a moment.
    async fn start_helper(&self, transport: AdbTransport) {
        self.set_enhanced(EnhancedState::Starting, transport).await;
        tokio::time::sleep(Duration::from_millis(1_800)).await;
        self.set_enhanced(EnhancedState::Ready, transport).await;
    }

    pub(super) async fn mock_start_adb_pairing(&self) -> Result<(String, String)> {
        let generation = {
            let mut st = self.state.lock().await;
            if st.info.adb_state != AdbState::Ready {
                return Err(BackendError::Daemon(
                    st.info.adb_state.summary(&st.info.adb_version),
                ));
            }
            st.enhance.pairing_generation += 1;
            st.enhance.pairing_active = true;
            st.enhance.code_entered = false;
            st.enhance.pairing_generation
        };
        let service = format!("studio-tether-{generation:04x}a7");
        let payload = format!("WIFI:T:ADB;S:{service};P:m0ckPa55w0rd{generation};;");
        let me = self.clone();
        tokio::spawn(async move { me.run_adb_pairing(generation).await });
        Ok((payload, service))
    }

    /// waiting (until "scanned" after 7 s, or a code is entered) → pairing →
    /// connecting → linking → done, then the helper starts.
    async fn run_adb_pairing(&self, generation: u64) {
        let current = |st: &State| st.enhance.pairing_generation == generation;
        self.emit_adb_stage(AdbPairingStage::Waiting, "").await;
        for _ in 0..70 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let st = self.state.lock().await;
            if !current(&st) {
                return;
            }
            if st.enhance.code_entered {
                break;
            }
        }
        for (stage, pause) in [
            (AdbPairingStage::Pairing, 1_200),
            (AdbPairingStage::Connecting, 1_200),
            (AdbPairingStage::Linking, 1_000),
        ] {
            self.emit_adb_stage(stage, "").await;
            tokio::time::sleep(Duration::from_millis(pause)).await;
            if !current(&*self.state.lock().await) {
                return;
            }
        }
        self.state.lock().await.enhance.pairing_active = false;
        // `done` carries the id of the device that was linked.
        self.emit_adb_stage(AdbPairingStage::Done, PHONE_ID).await;
        self.start_helper(AdbTransport::Wifi).await;
    }

    pub(super) async fn mock_pair_adb_with_code(&self, code: &str) -> Result<()> {
        let failed = {
            let mut st = self.state.lock().await;
            if !st.enhance.pairing_active {
                return Err(BackendError::Daemon(
                    "The phone is not showing a pairing code".into(),
                ));
            }
            if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
                return Err(BackendError::Daemon("The code has six digits".into()));
            }
            // "000000" is the mock's wrong code.
            if code == "000000" {
                st.enhance.pairing_generation += 1;
                st.enhance.pairing_active = false;
                true
            } else {
                st.enhance.code_entered = true;
                false
            }
        };
        if failed {
            self.emit_adb_stage(AdbPairingStage::Failed, "The phone did not accept the code")
                .await;
        }
        Ok(())
    }

    pub(super) async fn mock_cancel_adb_pairing(&self) -> Result<()> {
        let was_active = {
            let mut st = self.state.lock().await;
            st.enhance.pairing_generation += 1;
            std::mem::replace(&mut st.enhance.pairing_active, false)
        };
        if was_active {
            // The daemon reports a cancel as `failed` / `cancelled`.
            self.emit_adb_stage(AdbPairingStage::Failed, "cancelled")
                .await;
        }
        Ok(())
    }

    pub(super) async fn mock_set_up_enhanced(&self, device_id: &str) -> Result<()> {
        {
            let st = self.state.lock().await;
            st.require_phone(device_id)?;
            if st.info.adb_state != AdbState::Ready {
                return Err(BackendError::Daemon(
                    st.info.adb_state.summary(&st.info.adb_version),
                ));
            }
            if st.phone().is_some_and(|d| !d.connected) {
                return Err(BackendError::Daemon("The phone is not connected".into()));
            }
        }
        let me = self.clone();
        tokio::spawn(async move { me.start_helper(AdbTransport::Usb).await });
        Ok(())
    }

    pub(super) async fn mock_restart_helper(&self, device_id: &str) -> Result<()> {
        let (ended, transport) = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            let d = st.phone().cloned().unwrap_or_default();
            if matches!(
                d.enhanced_state,
                EnhancedState::Unavailable | EnhancedState::NotSetUp
            ) {
                return Err(BackendError::Daemon(
                    "The phone screen is not set up".into(),
                ));
            }
            let ended: Vec<String> = st
                .enhance
                .mirrors
                .drain(..)
                .map(|(id, task, _)| {
                    task.abort();
                    id
                })
                .collect();
            let transport = if d.adb_transport == AdbTransport::Usb {
                AdbTransport::Usb
            } else {
                AdbTransport::Wifi
            };
            (ended, transport)
        };
        for mirror_id in ended {
            self.emit(BackendEvent::MirrorEnded {
                device_id: PHONE_ID.into(),
                mirror_id,
                reason: "socket_closed".into(),
            })
            .await;
        }
        let me = self.clone();
        tokio::spawn(async move { me.start_helper(transport).await });
        Ok(())
    }

    pub(super) async fn mock_enable_wireless_debugging(&self, device_id: &str) -> Result<()> {
        {
            let st = self.state.lock().await;
            st.require_phone(device_id)?;
            if !st.phone().is_some_and(|d| d.can_rearm_adb) {
                return Err(BackendError::Daemon(
                    "The Tetheron app is not allowed to change this setting".into(),
                ));
            }
        }
        let me = self.clone();
        tokio::spawn(async move { me.start_helper(AdbTransport::Wifi).await });
        Ok(())
    }

    async fn require_ready(&self, device_id: &str) -> Result<()> {
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        if st.phone().map(|d| d.enhanced_state) != Some(EnhancedState::Ready) {
            return Err(not_ready());
        }
        Ok(())
    }

    pub(super) async fn mock_start_mirror(
        &self,
        device_id: &str,
        options: &MirrorOptions,
    ) -> Result<(String, OwnedFd)> {
        self.require_ready(device_id).await?;
        let app = options.app.clone();
        {
            let st = self.state.lock().await;
            match &app {
                Some(package) if !st.enhance.apps.iter().any(|a| a.package == *package) => {
                    return Err(BackendError::Daemon(format!(
                        "The app {package} is not installed on the phone"
                    )));
                }
                // A second mirror of the main display answers `busy`.
                None if st
                    .phone()
                    .is_some_and(|d| d.mirrors.iter().any(|m| m.kind == "main")) =>
                {
                    return Err(BackendError::Daemon(
                        "The phone screen is already being shown".into(),
                    ));
                }
                _ => {}
            }
        }
        let (ours, theirs) = std::os::unix::net::UnixStream::pair()
            .map_err(|e| BackendError::Daemon(format!("socketpair: {e}")))?;
        ours.set_nonblocking(true)
            .map_err(|e| BackendError::Daemon(e.to_string()))?;
        let stream = tokio::net::UnixStream::from_std(ours)
            .map_err(|e| BackendError::Daemon(e.to_string()))?;
        let id = {
            let mut st = self.state.lock().await;
            st.enhance.next_mirror += 1;
            let id = format!("mirror-{}", st.enhance.next_mirror);
            let me = self.clone();
            let task_id = id.clone();
            let ctl = std::sync::Arc::new(MirrorCtl {
                app: app.is_some(),
                landscape: (options.width.unwrap_or(1080) > options.height.unwrap_or(1920)).into(),
                ..Default::default()
            });
            let task_ctl = ctl.clone();
            let task = tokio::spawn(async move { me.run_mirror(task_id, stream, task_ctl).await });
            st.enhance
                .mirrors
                .push((id.clone(), task.abort_handle(), ctl));
            let display_id = if app.is_some() {
                10 + st.enhance.next_mirror as u32
            } else {
                0
            };
            if let Some(d) = st.phone_mut() {
                d.mirrors.push(MirrorInfo {
                    id: id.clone(),
                    kind: if app.is_some() { "app" } else { "main" }.into(),
                    package: app.clone().unwrap_or_default(),
                    // Ignored for app mirrors.
                    screen_off: options.screen_off && app.is_none(),
                    display_id,
                });
            }
            id
        };
        info!(mirror = %id, ?options, "mock mirror started");
        self.emit_device(PHONE_ID).await;
        Ok((id, OwnedFd::from(theirs)))
    }

    /// The fake phone: plays the clips at 30 fps with the real record
    /// framing and decodes whatever input records come back.
    async fn run_mirror(
        &self,
        id: String,
        stream: tokio::net::UnixStream,
        ctl: std::sync::Arc<MirrorCtl>,
    ) {
        use std::sync::atomic::Ordering;
        use tether_proto::v1::input_event::Event;
        // Back at the root of an app closes its last task: `app_closed`.
        let closed = std::sync::Arc::new(tokio::sync::Notify::new());
        let rotate_after = std::env::var("TETHER_MOCK_ROTATE")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(9);
        let (mut rd, mut wr) = stream.into_split();

        // Input records, desktop → phone.
        let me = self.clone();
        let input_id = id.clone();
        let input_ctl = ctl.clone();
        let input_closed = closed.clone();
        let input_task = tokio::spawn(async move {
            let mut parser = RecordParser::new();
            let mut buf = vec![0u8; 4096];
            loop {
                match rd.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => parser.push(&buf[..n]),
                }
                while let Ok(Some(record)) = parser.next_record() {
                    if record.kind != KIND_INPUT {
                        debug!(kind = record.kind, "mock mirror: unexpected record kind");
                        continue;
                    }
                    match decode_input(&record.payload) {
                        Ok(event) => {
                            debug!(mirror = %input_id, ?event, "mock mirror input");
                            if input_ctl.app
                                && matches!(&event.event, Some(Event::Key(k))
                                    if k.keycode == 4 && k.action == 2)
                            {
                                input_closed.notify_one();
                            }
                            let mut st = me.state.lock().await;
                            if st.enhance.inputs.len() >= INPUT_LOG_MAX {
                                st.enhance.inputs.remove(0);
                            }
                            st.enhance.inputs.push(event);
                        }
                        Err(e) => debug!("mock mirror: bad input record: {e}"),
                    }
                }
            }
        });

        // Video, phone → desktop.
        let mut pts = 0u64;
        let mut landscape = ctl.landscape.load(Ordering::Relaxed);
        let mut resized = ctl.resized.load(Ordering::Relaxed);
        let mut app_closed = false;
        let mut tick = tokio::time::interval(Duration::from_micros(clips::FRAME_INTERVAL_US));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut since_rotation = Duration::ZERO;
        'stream: loop {
            let (clip, (w, h)) = if landscape {
                (clips::LANDSCAPE, clips::LANDSCAPE_SIZE)
            } else {
                (clips::PORTRAIT, clips::PORTRAIT_SIZE)
            };
            if wr.write_all(&clips::meta_record(w, h)).await.is_err() {
                break;
            }
            loop {
                // One pass through the clip; a record that is not a frame
                // (codec config) goes out together with the frame after it.
                let records = clips::video_records(clip, &mut pts);
                let mut pending: Vec<u8> = Vec::new();
                for record in records {
                    // Byte 13 is the flags byte: header (5) + PTS (8).
                    let is_config = record.get(13).is_some_and(|f| f & 1 != 0);
                    pending.extend_from_slice(&record);
                    if is_config {
                        continue;
                    }
                    tokio::select! {
                        _ = tick.tick() => {}
                        _ = closed.notified() => {
                            app_closed = true;
                            break 'stream;
                        }
                    }
                    if wr.write_all(&pending).await.is_err() {
                        break 'stream;
                    }
                    pending.clear();
                    since_rotation += Duration::from_micros(clips::FRAME_INTERVAL_US);
                }
                if ctl.app {
                    // An app's display changes only when the window asks.
                    let now = ctl.resized.load(Ordering::Relaxed);
                    if now != resized {
                        resized = now;
                        landscape = ctl.landscape.load(Ordering::Relaxed);
                        debug!(mirror = %id, landscape, "mock app display resized");
                        break;
                    }
                } else if rotate_after > 0 && since_rotation >= Duration::from_secs(rotate_after) {
                    since_rotation = Duration::ZERO;
                    landscape = !landscape;
                    debug!(mirror = %id, landscape, "mock mirror rotates");
                    break;
                }
            }
        }
        // The window closed its end, or the app went away.
        input_task.abort();
        drop(wr);
        debug!(mirror = %id, app_closed, "mock mirror connection closed");
        self.forget_mirror(&id).await;
        if app_closed {
            self.emit(BackendEvent::MirrorEnded {
                device_id: PHONE_ID.into(),
                mirror_id: id,
                reason: "app_closed".into(),
            })
            .await;
        }
    }

    async fn forget_mirror(&self, id: &str) {
        {
            let mut st = self.state.lock().await;
            st.enhance.mirrors.retain(|(m, _, _)| m != id);
            if let Some(d) = st.phone_mut() {
                d.mirrors.retain(|m| m.id != id);
            }
        }
        self.emit_device(PHONE_ID).await;
    }

    pub(super) async fn mock_configure_mirror(
        &self,
        device_id: &str,
        mirror_id: &str,
        config: MirrorConfig,
    ) -> Result<()> {
        self.require_ready(device_id).await?;
        {
            let mut st = self.state.lock().await;
            let Some(m) = st
                .phone_mut()
                .and_then(|d| d.mirrors.iter_mut().find(|m| m.id == mirror_id))
            else {
                return Err(BackendError::Daemon("No such mirror".into()));
            };
            if let Some(off) = config.screen_off {
                if m.kind == "main" {
                    m.screen_off = off;
                }
            }
            let is_app = m.kind == "app";
            if let (Some(w), Some(h)) = (config.width, config.height) {
                if !is_app {
                    return Err(BackendError::Daemon(
                        "Only an app's window can be resized".into(),
                    ));
                }
                use std::sync::atomic::Ordering;
                if let Some((_, _, ctl)) =
                    st.enhance.mirrors.iter().find(|(id, _, _)| id == mirror_id)
                {
                    ctl.landscape.store(w > h, Ordering::Relaxed);
                    ctl.resized.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        debug!(mirror = %mirror_id, ?config, "mock mirror configured");
        self.emit_device(PHONE_ID).await;
        Ok(())
    }

    pub(super) async fn mock_stop_mirror(&self, device_id: &str, mirror_id: &str) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            if let Some(pos) = st
                .enhance
                .mirrors
                .iter()
                .position(|(m, _, _)| m == mirror_id)
            {
                // Aborting drops the socket: the window sees end-of-file.
                st.enhance.mirrors.remove(pos).1.abort();
            }
        }
        self.forget_mirror(mirror_id).await;
        Ok(())
    }

    pub(super) async fn mock_get_grants(&self, device_id: &str) -> Result<Vec<GrantItem>> {
        self.require_ready(device_id).await?;
        tokio::time::sleep(Duration::from_millis(250)).await;
        Ok(self.state.lock().await.enhance.grants.clone())
    }

    pub(super) async fn mock_apply_grants(
        &self,
        device_id: &str,
        items: &[String],
    ) -> Result<Vec<GrantItem>> {
        self.require_ready(device_id).await?;
        tokio::time::sleep(Duration::from_millis(700)).await;
        let result = {
            let mut st = self.state.lock().await;
            let mut result = Vec::new();
            let known = |name: &str| GRANTS.iter().any(|(n, _)| *n == name);
            for name in items.iter().filter(|n| !known(n)) {
                result.push(GrantItem {
                    name: name.clone(),
                    granted: false,
                    detail: "unknown_item".into(),
                });
            }
            for g in st.enhance.grants.iter_mut() {
                if !items.is_empty() && !items.contains(&g.name) {
                    continue;
                }
                if g.name == FAILING_GRANT {
                    g.detail = "This Android version does not allow it".into();
                } else {
                    g.granted = true;
                    g.detail.clear();
                }
                result.push(g.clone());
            }
            let can_rearm = st
                .enhance
                .grants
                .iter()
                .any(|g| g.name == "write_secure_settings" && g.granted);
            if let Some(d) = st.phone_mut() {
                d.can_rearm_adb = can_rearm;
            }
            result
        };
        self.emit_device(PHONE_ID).await;
        Ok(result)
    }

    pub(super) async fn mock_set_screen_power(&self, device_id: &str, on: bool) -> Result<()> {
        self.require_ready(device_id).await?;
        debug!(on, "mock screen power");
        Ok(())
    }

    pub(super) async fn mock_get_apps(&self, device_id: &str) -> Result<Vec<AppInfo>> {
        let st = self.state.lock().await;
        st.require_phone(device_id)?;
        // `TETHER_MOCK_APPS=error` shows the error state.
        if std::env::var("TETHER_MOCK_APPS").as_deref() == Ok("error") {
            return Err(BackendError::Daemon(
                "The phone did not send its app list".into(),
            ));
        }
        Ok(st.enhance.apps.clone())
    }

    pub(super) async fn mock_start_app(&self, device_id: &str, package: &str) -> Result<()> {
        self.require_ready(device_id).await?;
        let st = self.state.lock().await;
        if !st.enhance.apps.iter().any(|a| a.package == package) {
            return Err(BackendError::Daemon(format!(
                "The app {package} is not installed on the phone"
            )));
        }
        info!(package, "mock: app started on the phone's own screen");
        Ok(())
    }

    /// `PhoneAudio` write: remembered at once; capture follows when ready.
    pub(super) async fn mock_set_phone_audio(&self, device_id: &str, on: bool) -> Result<()> {
        let ready = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            st.enhance.audio_generation += 1;
            let Some(d) = st.phone_mut() else {
                return Err(BackendError::UnknownDevice);
            };
            d.phone_audio = on;
            if !on {
                d.phone_audio_state = PhoneAudioState::Off;
                d.phone_audio_detail.clear();
            }
            d.enhanced_state == EnhancedState::Ready
        };
        self.emit_device(PHONE_ID).await;
        if on && ready {
            let me = self.clone();
            tokio::spawn(async move { me.run_phone_audio().await });
        }
        Ok(())
    }

    /// starting → playing (`output`), or what `TETHER_MOCK_AUDIO` says
    /// (`unsupported`, `error`, `playback`, `playback_dup`).
    async fn run_phone_audio(&self) {
        let generation = self.state.lock().await.enhance.audio_generation;
        let set = |state: PhoneAudioState, detail: &'static str| {
            let me = self.clone();
            async move {
                {
                    let mut st = me.state.lock().await;
                    if st.enhance.audio_generation != generation {
                        return false;
                    }
                    if let Some(d) = st.phone_mut() {
                        d.phone_audio_state = state;
                        d.phone_audio_detail = detail.into();
                    }
                }
                me.emit_device(PHONE_ID).await;
                true
            }
        };
        if !set(PhoneAudioState::Starting, "").await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1_200)).await;
        let (state, detail) = match std::env::var("TETHER_MOCK_AUDIO").as_deref() {
            Ok("unsupported") => (PhoneAudioState::Unsupported, "needs Android 13 or newer"),
            Ok("error") => (PhoneAudioState::Error, "capture_error"),
            Ok("playback") => (PhoneAudioState::Playing, "playback"),
            Ok("playback_dup") => (PhoneAudioState::Playing, "playback_dup"),
            _ => (PhoneAudioState::Playing, "output"),
        };
        set(state, detail).await;
    }

    /// Input events received from mirror windows so far (tests).
    #[cfg(test)]
    pub async fn mirror_inputs(&self) -> Vec<InputEvent> {
        self.state.lock().await.enhance.inputs.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, EventReceiver};
    use crate::mirror::framing::{encode_input, read_records, MirrorRecord};
    use crate::mirror::input::{key_event, paste_event, KEYCODE_BACK};
    use std::io::Write;
    use std::ops::ControlFlow;
    use std::sync::Arc;
    use tether_proto::v1::{input_event, InputAction};

    fn backend() -> (Arc<MockBackend>, EventReceiver) {
        // Deterministic regardless of the developer's environment.
        std::env::remove_var("TETHER_MOCK_ENHANCED");
        std::env::remove_var("TETHER_MOCK_ADB");
        let (tx, rx) = async_channel::unbounded();
        (MockBackend::new(tx), rx)
    }

    async fn phone(b: &MockBackend) -> DeviceSnapshot {
        b.list_devices()
            .await
            .unwrap()
            .into_iter()
            .find(|d| d.id == PHONE_ID)
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ready_phone_has_abilities_and_grants_apply() {
        let (b, _rx) = backend();
        let d = phone(&b).await;
        assert_eq!(d.enhanced_state, EnhancedState::Ready);
        assert!(d.enhanced_abilities.iter().any(|a| a == "mirror.main"));
        assert!(d.has_capability("enhance"));
        assert!(!d.can_rearm_adb);
        let info = b.daemon_info().await.unwrap();
        assert_eq!(info.adb_state, AdbState::Ready);

        let grants = b.get_grants(PHONE_ID).await.unwrap();
        assert_eq!(grants.len(), GRANTS.len());
        let one = b
            .apply_grants(PHONE_ID, &["write_secure_settings".to_owned()])
            .await
            .unwrap();
        assert_eq!(one.len(), 1);
        assert!(one[0].granted);
        assert!(phone(&b).await.can_rearm_adb);
        let all = b.apply_grants(PHONE_ID, &[]).await.unwrap();
        assert_eq!(all.len(), GRANTS.len());
        let failed: Vec<_> = all.iter().filter(|g| !g.granted).collect();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].name, FAILING_GRANT);
        assert!(!failed[0].detail.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pairing_with_a_code_runs_through_the_stages() {
        let (b, rx) = backend();
        assert!(b.pair_adb_with_code("123456").await.is_err(), "not pairing");
        let (payload, service) = b.start_adb_pairing().await.unwrap();
        let parsed = crate::backend::enhance::AdbQrPayload::parse(&payload).unwrap();
        assert_eq!(parsed.service, service);
        b.pair_adb_with_code("123456").await.unwrap();
        let mut stages = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while tokio::time::Instant::now() < deadline {
            let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await else {
                break;
            };
            if let BackendEvent::AdbPairingChanged { stage, .. } = ev {
                stages.push(stage);
                if stage == AdbPairingStage::Done {
                    break;
                }
            }
        }
        assert_eq!(
            stages,
            [
                AdbPairingStage::Waiting,
                AdbPairingStage::Pairing,
                AdbPairingStage::Connecting,
                AdbPairingStage::Linking,
                AdbPairingStage::Done
            ]
        );
        // A wrong code fails the next attempt.
        b.start_adb_pairing().await.unwrap();
        b.pair_adb_with_code("000000").await.unwrap();
        let mut failed = false;
        while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await {
            if let BackendEvent::AdbPairingChanged {
                stage: AdbPairingStage::Failed,
                detail,
            } = ev
            {
                assert!(!detail.is_empty());
                failed = true;
                break;
            }
        }
        assert!(failed);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mirror_streams_framed_video_and_reads_input() {
        let (b, _rx) = backend();
        let (id, fd) = b
            .start_mirror(PHONE_ID, &MirrorOptions::default())
            .await
            .unwrap();
        assert_eq!(phone(&b).await.mirrors.len(), 1);
        let stream = std::os::unix::net::UnixStream::from(fd);
        let mut writer = stream.try_clone().unwrap();
        // Read the meta and the first 20 frames on a blocking thread, the way
        // the mirror window does.
        let seen = tokio::task::spawn_blocking(move || {
            let mut metas = Vec::new();
            let mut frames = 0;
            let mut first_is_config = None;
            read_records(stream, |r| {
                match r {
                    MirrorRecord::Meta(m) => metas.push((m.width, m.height)),
                    MirrorRecord::Video(v) => {
                        first_is_config.get_or_insert(v.config);
                        if !v.config {
                            frames += 1;
                        }
                    }
                    MirrorRecord::Unknown(_) => {}
                }
                if frames >= 20 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            });
            (metas, frames, first_is_config)
        })
        .await
        .unwrap();
        assert_eq!(seen.0, [clips::PORTRAIT_SIZE]);
        assert_eq!(seen.1, 20);
        assert_eq!(seen.2, Some(true), "codec config comes first");

        // Input records travel the other way.
        writer
            .write_all(&encode_input(&key_event(
                InputAction::Down,
                KEYCODE_BACK,
                0,
                0,
            )))
            .unwrap();
        writer
            .write_all(&encode_input(&paste_event("from the desktop")))
            .unwrap();
        let mut inputs = Vec::new();
        for _ in 0..50 {
            inputs = b.mirror_inputs().await;
            if inputs.len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(matches!(
            &inputs[0].event,
            Some(input_event::Event::Key(k)) if k.keycode == KEYCODE_BACK
        ));
        assert!(matches!(
            &inputs[1].event,
            Some(input_event::Event::Paste(p)) if p.text == "from the desktop"
        ));

        b.configure_mirror(
            PHONE_ID,
            &id,
            MirrorConfig {
                screen_off: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(phone(&b).await.mirrors[0].screen_off);
        b.stop_mirror(PHONE_ID, &id).await.unwrap();
        assert!(phone(&b).await.mirrors.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn helper_methods_need_ready() {
        let (b, _rx) = backend();
        b.restart_helper(PHONE_ID).await.unwrap();
        // `starting` now.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(phone(&b).await.enhanced_state, EnhancedState::Starting);
        assert!(b.get_grants(PHONE_ID).await.is_err());
        assert!(b
            .start_mirror(PHONE_ID, &MirrorOptions::default())
            .await
            .is_err());
        assert!(b.enable_wireless_debugging(PHONE_ID).await.is_err());
    }

    /// Read records until `want` metas were seen (or the stream ends).
    fn read_metas(
        stream: std::os::unix::net::UnixStream,
        want: usize,
    ) -> tokio::task::JoinHandle<Vec<(u32, u32)>> {
        tokio::task::spawn_blocking(move || {
            let mut metas = Vec::new();
            let mut frames = 0;
            read_records(stream, |r| {
                match r {
                    MirrorRecord::Meta(m) => metas.push((m.width, m.height)),
                    MirrorRecord::Video(v) if !v.config => frames += 1,
                    _ => {}
                }
                // A few frames after the last meta, so the stream is live.
                if metas.len() >= want && frames >= 5 {
                    ControlFlow::Break(())
                } else {
                    if metas.len() < want {
                        frames = 0;
                    }
                    ControlFlow::Continue(())
                }
            });
            metas
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn app_list_and_start_app() {
        let (b, _rx) = backend();
        let d = phone(&b).await;
        assert!(d.has_capability("apps"));
        assert!(d.enhanced_abilities.iter().any(|a| a == "display.new"));
        let apps = b.get_apps(PHONE_ID).await.unwrap();
        assert_eq!(apps.len(), APPS.len());
        assert!(apps.iter().any(|a| a.system) && apps.iter().any(|a| !a.system));
        let firefox = apps
            .iter()
            .find(|a| a.package == "org.mozilla.firefox")
            .unwrap();
        assert_eq!(firefox.label, "Firefox");
        assert!(std::path::Path::new(&firefox.icon).is_file());
        // One app has no icon.
        assert!(apps.iter().any(|a| a.icon.is_empty()));
        b.start_app(PHONE_ID, "org.mozilla.firefox").await.unwrap();
        assert!(b.start_app(PHONE_ID, "not.installed").await.is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn app_mirror_resizes_and_closes_with_the_app() {
        let (b, rx) = backend();
        // The phone screen and an app window run side by side.
        let (screen_id, _screen_fd) = b
            .start_mirror(PHONE_ID, &MirrorOptions::default())
            .await
            .unwrap();
        assert!(
            b.start_mirror(PHONE_ID, &MirrorOptions::default())
                .await
                .is_err(),
            "a second mirror of the main display is refused"
        );
        let options = MirrorOptions {
            app: Some("org.mozilla.firefox".into()),
            width: Some(450),
            height: Some(800),
            dpi: Some(160),
            ..Default::default()
        };
        let (id, fd) = b.start_mirror(PHONE_ID, &options).await.unwrap();
        let mirrors = phone(&b).await.mirrors;
        assert_eq!(mirrors.len(), 2);
        let m = mirrors.iter().find(|m| m.id == id).unwrap();
        assert_eq!(m.kind, "app");
        assert_eq!(m.package, "org.mozilla.firefox");
        assert_ne!(m.display_id, 0);
        assert!(b
            .start_mirror(
                PHONE_ID,
                &MirrorOptions {
                    app: Some("not.installed".into()),
                    ..Default::default()
                }
            )
            .await
            .is_err());

        let stream = std::os::unix::net::UnixStream::from(fd);
        let mut writer = stream.try_clone().unwrap();
        let reader = read_metas(stream.try_clone().unwrap(), 2);
        // Resize to landscape while it streams: a new MirrorMeta follows.
        tokio::time::sleep(Duration::from_millis(300)).await;
        b.configure_mirror(
            PHONE_ID,
            &id,
            MirrorConfig {
                width: Some(1280),
                height: Some(720),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        // Resizing the phone's own screen is refused.
        assert!(b
            .configure_mirror(
                PHONE_ID,
                &screen_id,
                MirrorConfig {
                    width: Some(1280),
                    height: Some(720),
                    ..Default::default()
                },
            )
            .await
            .is_err());
        let metas = tokio::time::timeout(Duration::from_secs(15), reader)
            .await
            .expect("a new meta within 15 s")
            .unwrap();
        assert_eq!(metas, [clips::PORTRAIT_SIZE, clips::LANDSCAPE_SIZE]);

        // Back at the root closes the app: `app_closed`, connection ends.
        for action in [InputAction::Down, InputAction::Up] {
            writer
                .write_all(&encode_input(&key_event(action, KEYCODE_BACK, 0, 0)))
                .unwrap();
        }
        let mut ended = None;
        while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
            if let BackendEvent::MirrorEnded {
                mirror_id, reason, ..
            } = ev
            {
                ended = Some((mirror_id, reason));
                break;
            }
        }
        assert_eq!(ended, Some((id.clone(), "app_closed".to_owned())));
        let left = phone(&b).await.mirrors;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, screen_id);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn phone_audio_follows_the_switch_and_the_helper() {
        std::env::remove_var("TETHER_MOCK_AUDIO");
        let (b, _rx) = backend();
        assert_eq!(phone(&b).await.phone_audio_state, PhoneAudioState::Off);
        b.set_phone_audio(PHONE_ID, true).await.unwrap();
        let d = phone(&b).await;
        assert!(d.phone_audio);
        tokio::time::sleep(Duration::from_millis(1_600)).await;
        let d = phone(&b).await;
        assert_eq!(d.phone_audio_state, PhoneAudioState::Playing);
        assert_eq!(d.phone_audio_detail, "output");
        // The helper restarts: capture stops, the request stays, and it
        // resumes when the helper is back.
        b.restart_helper(PHONE_ID).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let d = phone(&b).await;
        assert!(d.phone_audio);
        assert_eq!(d.phone_audio_state, PhoneAudioState::Off);
        tokio::time::sleep(Duration::from_millis(3_600)).await;
        assert_eq!(phone(&b).await.phone_audio_state, PhoneAudioState::Playing);
        b.set_phone_audio(PHONE_ID, false).await.unwrap();
        let d = phone(&b).await;
        assert!(!d.phone_audio);
        assert_eq!(d.phone_audio_state, PhoneAudioState::Off);
    }
}
