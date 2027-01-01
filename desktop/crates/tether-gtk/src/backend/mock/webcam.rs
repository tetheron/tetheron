// SPDX-License-Identifier: GPL-3.0-or-later
//! Mock phone-as-webcam (Milestone 4.3): the machine's virtual camera
//! set-up (`SetUpWebcam` with a pretend password prompt), the per-phone
//! switch with its `starting` → `streaming` script, the phone's cameras and
//! the settings `ConfigureWebcam` changes. Nothing touches `/dev/video*`.
//!
//! Environment knobs:
//! - `TETHER_MOCK_WEBCAM_SETUP=not_installed|not_loaded|no_device|ready|
//!   unsupported` (initial `WebcamSetupState`, default `not_loaded`). From
//!   `not_installed`, "Check again" (`RefreshWebcamSetup`) moves on to
//!   `not_loaded`, as if the package had been installed meanwhile.
//! - `TETHER_MOCK_WEBCAM_SETUP_RESULT=fail|cancel` (what `SetUpWebcam`
//!   answers; default: it works).
//! - `TETHER_MOCK_WEBCAM=unsupported|error|busy` (what switching the webcam
//!   on leads to; default: it streams. `busy`: the tablet owns the webcam).
//! - `TETHER_MOCK_CAMERAS=1|2|4` (how many cameras the phone has, default 2).

use std::time::Duration;

use tracing::info;

use super::{MockBackend, State, PHONE_ID, TABLET_ID};
use crate::backend::webcam::selected_camera_index;
use crate::backend::{
    BackendError, CameraInfo, EnhancedState, Result, WebcamConfig, WebcamInfo, WebcamSettings,
    WebcamSetupAction, WebcamSetupState, WebcamState,
};

/// How long the pretend password prompt stays up.
const SETUP_DELAY: Duration = Duration::from_millis(if cfg!(test) { 60 } else { 1_500 });
/// How long the camera takes to start.
const START_DELAY: Duration = Duration::from_millis(if cfg!(test) { 60 } else { 1_200 });

const MOCK_DEVICE: &str = "/dev/video42";

/// What `SetUpWebcam` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SetupResult {
    #[default]
    Ok,
    /// The script fails (a Secure Boot key rejection).
    Fail,
    /// The password prompt was dismissed.
    Cancel,
}

/// What switching the webcam on leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartResult {
    #[default]
    Streaming,
    Unsupported,
    Error,
    /// Another phone owns the webcam.
    Busy,
}

/// Mock state of the webcam (lives in [`State`]).
#[derive(Default)]
pub struct WebcamMock {
    /// Bumped by everything that restarts or stops the capture; a pending
    /// start checks it.
    generation: u64,
    setup_result: SetupResult,
    start_result: StartResult,
}

fn invalid_args() -> BackendError {
    // The daemon's `org.tether.Error.InvalidArgs`.
    BackendError::Daemon("Tetheron sent a request the service did not accept".into())
}

fn cameras(count: usize) -> Vec<CameraInfo> {
    let sizes = vec![(1920, 1080), (1280, 720), (640, 480)];
    let all = vec![
        CameraInfo {
            id: "0".into(),
            facing: "back".into(),
            sensor_orientation: 90,
            sizes: sizes.clone(),
            fps: vec![15, 24, 30, 60],
            torch: true,
            max_zoom: 8.0,
        },
        CameraInfo {
            id: "1".into(),
            facing: "front".into(),
            sensor_orientation: 270,
            sizes: sizes[1..].to_vec(),
            fps: vec![15, 30],
            torch: false,
            max_zoom: 1.0,
        },
        CameraInfo {
            id: "2".into(),
            facing: "back".into(),
            sensor_orientation: 90,
            sizes: sizes.clone(),
            fps: vec![30],
            torch: false,
            max_zoom: 2.0,
        },
        CameraInfo {
            id: "3".into(),
            facing: "external".into(),
            sensor_orientation: 0,
            sizes,
            fps: vec![30],
            torch: false,
            max_zoom: 1.0,
        },
    ];
    all.into_iter().take(count.clamp(1, 4)).collect()
}

fn setup_detail(state: WebcamSetupState) -> &'static str {
    match state {
        WebcamSetupState::NotInstalled => {
            "The v4l2loopback module is not installed for kernel 6.8.0-45-generic."
        }
        WebcamSetupState::Unsupported => "tetherd was built without the webcam feature.",
        _ => "",
    }
}

/// Initial daemon/device values (called from `MockBackend::new`).
pub fn init(state: &mut State) {
    let setup = match std::env::var("TETHER_MOCK_WEBCAM_SETUP") {
        Ok(s) if WebcamSetupState::parse(&s) != WebcamSetupState::Unknown => {
            WebcamSetupState::parse(&s)
        }
        _ => WebcamSetupState::NotLoaded,
    };
    state.webcam.setup_result = match std::env::var("TETHER_MOCK_WEBCAM_SETUP_RESULT").as_deref() {
        Ok("fail") => SetupResult::Fail,
        Ok("cancel") => SetupResult::Cancel,
        _ => SetupResult::Ok,
    };
    state.webcam.start_result = match std::env::var("TETHER_MOCK_WEBCAM").as_deref() {
        Ok("unsupported") => StartResult::Unsupported,
        Ok("error") => StartResult::Error,
        Ok("busy") => StartResult::Busy,
        _ => StartResult::Streaming,
    };
    let count = std::env::var("TETHER_MOCK_CAMERAS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(2);
    apply_setup(state, setup);
    if state.webcam.start_result == StartResult::Busy {
        state.info.webcam.owner = TABLET_ID.into();
    }
    if let Some(d) = state.phone_mut() {
        d.cameras = cameras(count);
        d.webcam_settings = WebcamSettings::default();
    }
}

fn apply_setup(state: &mut State, setup: WebcamSetupState) {
    let w = &mut state.info.webcam;
    w.state = setup;
    w.detail = setup_detail(setup).into();
    w.device = if setup == WebcamSetupState::Ready {
        MOCK_DEVICE.into()
    } else {
        String::new()
    };
}

/// What streams for the selected camera.
fn stream_info(cameras: &[CameraInfo], settings: &WebcamSettings) -> WebcamInfo {
    let Some(cam) = selected_camera_index(cameras, &settings.camera).map(|i| &cameras[i]) else {
        return WebcamInfo::default();
    };
    // The listed size closest to the output size, as the daemon asks for.
    let (width, height) = cam
        .sizes
        .iter()
        .copied()
        .min_by_key(|(w, h)| w.abs_diff(1280) + h.abs_diff(720))
        .unwrap_or((1280, 720));
    WebcamInfo {
        camera: cam.id.clone(),
        facing: cam.facing.clone(),
        width,
        height,
        fps: 30,
        out_width: 1280,
        out_height: 720,
        out_fps: 30,
        decoder: "avdec_h264".into(),
    }
}

impl MockBackend {
    /// `Webcam` write: remembered at once; the camera follows when the
    /// helper and the virtual camera are ready.
    pub(super) async fn mock_set_webcam(&self, device_id: &str, on: bool) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            if on && st.webcam.start_result == StartResult::Busy {
                // `org.tether.Error.Failed` (`busy`).
                return Err(BackendError::Daemon("busy".into()));
            }
            st.webcam.generation += 1;
            let Some(d) = st.phone_mut() else {
                return Err(BackendError::UnknownDevice);
            };
            d.webcam = on;
            d.webcam_state = WebcamState::Off;
            d.webcam_detail.clear();
            d.webcam_info = WebcamInfo::default();
            // The torch is off at every start.
            d.webcam_settings.torch = false;
            st.info.webcam.owner = if on { PHONE_ID.into() } else { String::new() };
        }
        self.emit_daemon().await;
        self.emit_device(PHONE_ID).await;
        if on {
            if let Some(generation) = self.begin_webcam().await {
                let me = self.clone();
                tokio::spawn(async move { me.finish_webcam(generation).await });
            }
        }
        Ok(())
    }

    /// The helper came or went: the camera only runs while it is ready.
    pub(super) async fn webcam_helper_changed(&self) {
        let wanted = {
            let mut st = self.state.lock().await;
            st.webcam.generation += 1;
            let Some(d) = st.phone_mut() else { return };
            if d.webcam_state != WebcamState::Off {
                d.webcam_state = WebcamState::Off;
                d.webcam_detail.clear();
                d.webcam_info = WebcamInfo::default();
                d.webcam_settings.torch = false;
            }
            d.webcam
        };
        if wanted {
            // `Webcam` stays requested across helper restarts.
            self.run_webcam().await;
        }
    }

    /// off (with the reason) while something is missing, else starting →
    /// streaming, or what `TETHER_MOCK_WEBCAM` says.
    async fn run_webcam(&self) {
        if let Some(generation) = self.begin_webcam().await {
            self.finish_webcam(generation).await;
        }
    }

    /// The immediate part: `starting`, or off with the reason. Returns the
    /// generation to finish when the camera is starting.
    async fn begin_webcam(&self) -> Option<u64> {
        let (generation, starting) = {
            let mut st = self.state.lock().await;
            let generation = st.webcam.generation;
            let setup_ready = st.info.webcam.state == WebcamSetupState::Ready;
            let d = st.phone_mut()?;
            if !d.webcam {
                return None;
            }
            let waiting = if d.enhanced_state != EnhancedState::Ready {
                Some("Waiting for the enhanced tier…")
            } else if !setup_ready {
                Some("Set up the virtual camera first")
            } else {
                None
            };
            d.webcam_info = WebcamInfo::default();
            match waiting {
                Some(why) => {
                    d.webcam_state = WebcamState::Off;
                    d.webcam_detail = why.into();
                }
                None => {
                    d.webcam_state = WebcamState::Starting;
                    d.webcam_detail.clear();
                }
            }
            (generation, waiting.is_none())
        };
        self.emit_device(PHONE_ID).await;
        starting.then_some(generation)
    }

    async fn finish_webcam(&self, generation: u64) {
        tokio::time::sleep(START_DELAY).await;
        {
            let mut st = self.state.lock().await;
            if st.webcam.generation != generation {
                return;
            }
            let result = st.webcam.start_result;
            let Some(d) = st.phone_mut() else { return };
            match result {
                StartResult::Unsupported => {
                    d.webcam_state = WebcamState::Unsupported;
                    d.webcam_detail = "the helper cannot open a camera on this phone".into();
                }
                StartResult::Error => {
                    d.webcam_state = WebcamState::Error;
                    d.webcam_detail = "camera_disabled".into();
                }
                StartResult::Streaming | StartResult::Busy => {
                    d.webcam_state = WebcamState::Streaming;
                    d.webcam_detail.clear();
                    d.webcam_info = stream_info(&d.cameras, &d.webcam_settings);
                }
            }
        }
        self.emit_device(PHONE_ID).await;
    }

    /// `ConfigureWebcam`: checks the values like the daemon, stores them and
    /// applies them to a running webcam at once.
    pub(super) async fn mock_configure_webcam(
        &self,
        device_id: &str,
        config: WebcamConfig,
    ) -> Result<()> {
        let restart = {
            let mut st = self.state.lock().await;
            st.require_phone(device_id)?;
            let Some(d) = st.phone_mut() else {
                return Err(BackendError::UnknownDevice);
            };
            let mut new = d.webcam_settings.clone();
            let mut camera_changed = false;
            if let Some(camera) = config.camera {
                let known = matches!(camera.as_str(), "front" | "back")
                    || d.cameras.iter().any(|c| c.id == camera);
                if !known {
                    return Err(invalid_args());
                }
                let before = selected_camera_index(&d.cameras, &new.camera);
                new.camera = camera;
                camera_changed = before != selected_camera_index(&d.cameras, &new.camera);
            }
            if let Some(rotation) = config.rotation {
                if !matches!(rotation, 0 | 90 | 180 | 270) {
                    return Err(invalid_args());
                }
                new.rotation = rotation;
            }
            if let Some(flip) = config.flip {
                new.flip = flip;
            }
            let cam = selected_camera_index(&d.cameras, &new.camera).map(|i| d.cameras[i].clone());
            let (has_torch, max_zoom) = cam.map_or((false, 1.0), |c| (c.torch, c.max_zoom));
            if let Some(torch) = config.torch {
                if torch && !has_torch {
                    // `org.tether.Error.NotSupported`.
                    return Err(BackendError::Daemon("This camera has no torch".into()));
                }
                new.torch = torch;
            }
            if let Some(zoom) = config.zoom {
                if !zoom.is_finite() || zoom < 1.0 {
                    return Err(invalid_args());
                }
                new.zoom = zoom;
            }
            // What the new camera cannot do is dropped.
            new.torch &= has_torch;
            new.zoom = new.zoom.clamp(1.0, max_zoom.max(1.0));
            info!(?new, "mock: webcam settings");
            d.webcam_settings = new;
            let running = matches!(
                d.webcam_state,
                WebcamState::Starting | WebcamState::Streaming
            );
            if camera_changed && running {
                st.webcam.generation += 1;
                true
            } else {
                false
            }
        };
        if restart {
            // A camera change restarts the capture; the device stays open.
            let me = self.clone();
            tokio::spawn(async move { me.run_webcam().await });
        } else {
            self.emit_device(PHONE_ID).await;
        }
        Ok(())
    }

    /// `SetUpWebcam(action)`: waits like the password prompt would, then
    /// answers what the mock was told to.
    pub(super) async fn mock_set_up_webcam(&self, action: WebcamSetupAction) -> Result<()> {
        {
            let st = self.state.lock().await;
            match st.info.webcam.state {
                WebcamSetupState::Unsupported | WebcamSetupState::Unknown => {
                    // `org.tether.Error.NotSupported`.
                    return Err(BackendError::Daemon(
                        "This is not available with this phone or computer".into(),
                    ));
                }
                _ => {}
            }
        }
        tokio::time::sleep(SETUP_DELAY).await;
        let now_ready = {
            let mut st = self.state.lock().await;
            match st.webcam.setup_result {
                SetupResult::Cancel => return Err(BackendError::Daemon("cancelled".into())),
                SetupResult::Fail => {
                    let reason = "modprobe: ERROR: could not insert 'v4l2loopback': Key was \
                                  rejected by service";
                    st.info.webcam.detail =
                        "The module could not be loaded: this computer uses Secure Boot and \
                         the module is not signed with a key it trusts."
                            .into();
                    drop(st);
                    self.emit_daemon().await;
                    return Err(BackendError::Daemon(reason.into()));
                }
                SetupResult::Ok => {}
            }
            if action != WebcamSetupAction::Remove
                && st.info.webcam.state == WebcamSetupState::NotInstalled
            {
                let reason = "modprobe: FATAL: Module v4l2loopback not found in directory \
                              /lib/modules/6.8.0-45-generic";
                return Err(BackendError::Daemon(reason.into()));
            }
            match action {
                WebcamSetupAction::Remove => {
                    // The loaded module stays until the next restart.
                    st.info.webcam.persistent = false;
                    false
                }
                WebcamSetupAction::Load | WebcamSetupAction::Persist => {
                    let was_ready = st.info.webcam.state == WebcamSetupState::Ready;
                    apply_setup(&mut st, WebcamSetupState::Ready);
                    if action == WebcamSetupAction::Persist {
                        st.info.webcam.persistent = true;
                    }
                    !was_ready
                }
            }
        };
        self.emit_daemon().await;
        if now_ready {
            // A webcam that was waiting for the device starts now.
            self.state.lock().await.webcam.generation += 1;
            self.run_webcam().await;
        }
        Ok(())
    }

    /// `RefreshWebcamSetup()`.
    pub(super) async fn mock_refresh_webcam_setup(&self) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            if st.info.webcam.state == WebcamSetupState::NotInstalled {
                // As if the user had installed the package meanwhile.
                apply_setup(&mut st, WebcamSetupState::NotLoaded);
            }
        }
        self.emit_daemon().await;
        Ok(())
    }

    /// Put the machine and the scripted answers in a known state (tests).
    #[cfg(test)]
    pub async fn set_webcam_script(
        &self,
        setup: WebcamSetupState,
        setup_result: SetupResult,
        start_result: StartResult,
        camera_count: usize,
    ) {
        let mut st = self.state.lock().await;
        apply_setup(&mut st, setup);
        st.info.webcam.persistent = false;
        st.info.webcam.owner = if start_result == StartResult::Busy {
            TABLET_ID.into()
        } else {
            String::new()
        };
        st.webcam.setup_result = setup_result;
        st.webcam.start_result = start_result;
        if let Some(d) = st.phone_mut() {
            d.cameras = cameras(camera_count);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::webcam::{camera_choices, is_cancelled, webcam_visible};
    use crate::backend::{Backend, BackendEvent, DeviceSnapshot, EventReceiver, WebcamSetup};
    use std::sync::Arc;

    async fn backend(
        setup: WebcamSetupState,
        setup_result: SetupResult,
        start_result: StartResult,
        cameras: usize,
    ) -> (Arc<MockBackend>, EventReceiver) {
        std::env::remove_var("TETHER_MOCK_ENHANCED");
        std::env::remove_var("TETHER_MOCK_ADB");
        let (tx, rx) = async_channel::unbounded();
        let b = MockBackend::new(tx);
        b.set_webcam_script(setup, setup_result, start_result, cameras)
            .await;
        (b, rx)
    }

    async fn phone(b: &MockBackend) -> DeviceSnapshot {
        b.list_devices()
            .await
            .unwrap()
            .into_iter()
            .find(|d| d.id == PHONE_ID)
            .unwrap()
    }

    async fn setup(b: &MockBackend) -> WebcamSetup {
        b.daemon_info().await.unwrap().webcam
    }

    async fn settle() {
        tokio::time::sleep(START_DELAY * 4).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_set_up_state_is_reachable() {
        for state in [
            WebcamSetupState::NotInstalled,
            WebcamSetupState::NotLoaded,
            WebcamSetupState::NoDevice,
            WebcamSetupState::Ready,
            WebcamSetupState::Unsupported,
        ] {
            let (b, _rx) = backend(state, SetupResult::Ok, StartResult::Streaming, 2).await;
            let s = setup(&b).await;
            assert_eq!(s.state, state);
            assert_eq!(s.device.is_empty(), state != WebcamSetupState::Ready);
            // The phone's helper has the camera ability, so the section shows.
            assert!(webcam_visible(&phone(&b).await, &s));
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn set_up_loads_persists_and_removes() {
        let (b, rx) = backend(
            WebcamSetupState::NotLoaded,
            SetupResult::Ok,
            StartResult::Streaming,
            2,
        )
        .await;
        b.set_up_webcam(WebcamSetupAction::Load).await.unwrap();
        let s = setup(&b).await;
        assert_eq!(s.state, WebcamSetupState::Ready);
        assert_eq!(s.device, MOCK_DEVICE);
        assert!(!s.persistent);
        // The change is announced as a daemon property change.
        let mut announced = false;
        while let Ok(ev) = rx.try_recv() {
            if let BackendEvent::DaemonChanged(info) = ev {
                announced |= info.webcam.state == WebcamSetupState::Ready;
            }
        }
        assert!(announced);

        b.set_up_webcam(WebcamSetupAction::Persist).await.unwrap();
        assert!(setup(&b).await.persistent);
        b.set_up_webcam(WebcamSetupAction::Remove).await.unwrap();
        let s = setup(&b).await;
        assert!(!s.persistent);
        // The loaded module stays until the next restart.
        assert_eq!(s.state, WebcamSetupState::Ready);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn set_up_can_fail_and_be_cancelled() {
        let (b, _rx) = backend(
            WebcamSetupState::NotLoaded,
            SetupResult::Fail,
            StartResult::Streaming,
            2,
        )
        .await;
        let err = b.set_up_webcam(WebcamSetupAction::Load).await.unwrap_err();
        assert!(!is_cancelled(&err));
        assert!(err.to_string().contains("Key was rejected"));
        let s = setup(&b).await;
        assert_eq!(s.state, WebcamSetupState::NotLoaded);
        assert!(s.detail.contains("Secure Boot"));

        let (b, _rx) = backend(
            WebcamSetupState::NotLoaded,
            SetupResult::Cancel,
            StartResult::Streaming,
            2,
        )
        .await;
        let err = b
            .set_up_webcam(WebcamSetupAction::Persist)
            .await
            .unwrap_err();
        assert!(is_cancelled(&err));
        let s = setup(&b).await;
        assert_eq!(s.state, WebcamSetupState::NotLoaded);
        assert!(!s.persistent);

        // Nothing to set up where the service cannot do it, and nothing to
        // load while the module is missing.
        let (b, _rx) = backend(
            WebcamSetupState::Unsupported,
            SetupResult::Ok,
            StartResult::Streaming,
            2,
        )
        .await;
        assert!(b.set_up_webcam(WebcamSetupAction::Load).await.is_err());
        let (b, _rx) = backend(
            WebcamSetupState::NotInstalled,
            SetupResult::Ok,
            StartResult::Streaming,
            2,
        )
        .await;
        assert!(b.set_up_webcam(WebcamSetupAction::Load).await.is_err());
        // "Check again" after installing the package.
        b.refresh_webcam_setup().await.unwrap();
        assert_eq!(setup(&b).await.state, WebcamSetupState::NotLoaded);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn webcam_follows_the_switch_the_set_up_and_the_helper() {
        let (b, _rx) = backend(
            WebcamSetupState::NotLoaded,
            SetupResult::Ok,
            StartResult::Streaming,
            2,
        )
        .await;
        assert_eq!(phone(&b).await.webcam_state, WebcamState::Off);
        // Switched on before the virtual camera exists: requested, waiting.
        b.set_webcam(PHONE_ID, true).await.unwrap();
        settle().await;
        let d = phone(&b).await;
        assert!(d.webcam);
        assert_eq!(d.webcam_state, WebcamState::Off);
        assert_eq!(d.webcam_detail, "Set up the virtual camera first");
        assert_eq!(setup(&b).await.owner, PHONE_ID);

        // Set-up finishes: the camera starts by itself.
        b.set_up_webcam(WebcamSetupAction::Load).await.unwrap();
        settle().await;
        let d = phone(&b).await;
        assert_eq!(d.webcam_state, WebcamState::Streaming);
        assert_eq!(d.webcam_info.facing, "back");
        assert_eq!(d.webcam_info.camera, "0");
        assert_eq!(
            (d.webcam_info.out_width, d.webcam_info.out_height),
            (1280, 720)
        );
        assert!(!d.webcam_info.decoder.is_empty());

        // The helper restarts: the capture stops, the request stays.
        b.restart_helper(PHONE_ID).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let d = phone(&b).await;
        assert!(d.webcam);
        assert_eq!(d.webcam_state, WebcamState::Off);
        assert_eq!(d.webcam_detail, "Waiting for the enhanced tier…");
        tokio::time::sleep(Duration::from_millis(3_000)).await;
        assert_eq!(phone(&b).await.webcam_state, WebcamState::Streaming);

        b.set_webcam(PHONE_ID, false).await.unwrap();
        let d = phone(&b).await;
        assert!(!d.webcam);
        assert_eq!(d.webcam_state, WebcamState::Off);
        assert_eq!(d.webcam_info, WebcamInfo::default());
        assert!(setup(&b).await.owner.is_empty());
        // Only the phone has a camera to offer.
        assert!(b.set_webcam(TABLET_ID, true).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_webcam_state_is_reachable() {
        for (script, state) in [
            (StartResult::Streaming, WebcamState::Streaming),
            (StartResult::Unsupported, WebcamState::Unsupported),
            (StartResult::Error, WebcamState::Error),
        ] {
            let (b, _rx) = backend(WebcamSetupState::Ready, SetupResult::Ok, script, 2).await;
            b.set_webcam(PHONE_ID, true).await.unwrap();
            // `starting` first.
            assert_eq!(phone(&b).await.webcam_state, WebcamState::Starting);
            settle().await;
            let d = phone(&b).await;
            assert_eq!(d.webcam_state, state);
            assert_eq!(d.webcam_detail.is_empty(), state == WebcamState::Streaming);
        }
        // Another phone owns the webcam.
        let (b, _rx) = backend(
            WebcamSetupState::Ready,
            SetupResult::Ok,
            StartResult::Busy,
            2,
        )
        .await;
        assert_eq!(setup(&b).await.owner, TABLET_ID);
        let err = b.set_webcam(PHONE_ID, true).await.unwrap_err();
        assert_eq!(err.to_string(), "busy");
        assert!(!phone(&b).await.webcam);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn settings_round_trip() {
        let (b, _rx) = backend(
            WebcamSetupState::Ready,
            SetupResult::Ok,
            StartResult::Streaming,
            2,
        )
        .await;
        let d = phone(&b).await;
        assert_eq!(d.webcam_settings, WebcamSettings::default());
        assert_eq!(d.cameras.len(), 2);
        let choices = camera_choices(&d.cameras);
        assert_eq!(choices[0].value, "back");
        assert_eq!(choices[1].value, "front");
        assert!(d.cameras[0].torch && d.cameras[0].can_zoom());
        assert!(!d.cameras[1].torch && !d.cameras[1].can_zoom());

        // One key at a time; the others stay.
        b.configure_webcam(
            PHONE_ID,
            WebcamConfig {
                rotation: Some(90),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        b.configure_webcam(
            PHONE_ID,
            WebcamConfig {
                flip: Some(true),
                torch: Some(true),
                zoom: Some(2.5),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            phone(&b).await.webcam_settings,
            WebcamSettings {
                camera: "back".into(),
                rotation: 90,
                flip: true,
                torch: true,
                zoom: 2.5,
            }
        );
        // Zoom is limited to what the camera can do.
        b.configure_webcam(
            PHONE_ID,
            WebcamConfig {
                zoom: Some(50.0),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!((phone(&b).await.webcam_settings.zoom - 8.0).abs() < f64::EPSILON);

        // A running webcam switches camera at once; the front camera has
        // neither torch nor zoom, rotation and flip stay.
        b.set_webcam(PHONE_ID, true).await.unwrap();
        settle().await;
        assert_eq!(phone(&b).await.webcam_info.facing, "back");
        b.configure_webcam(
            PHONE_ID,
            WebcamConfig {
                camera: Some("front".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        settle().await;
        let d = phone(&b).await;
        assert_eq!(d.webcam_state, WebcamState::Streaming);
        assert_eq!(d.webcam_info.facing, "front");
        assert_eq!(d.webcam_info.camera, "1");
        assert_eq!(
            d.webcam_settings,
            WebcamSettings {
                camera: "front".into(),
                rotation: 90,
                flip: true,
                torch: false,
                zoom: 1.0,
            }
        );

        // Refused: values outside the contract, a torch the camera lacks.
        for bad in [
            WebcamConfig {
                rotation: Some(45),
                ..Default::default()
            },
            WebcamConfig {
                camera: Some("9".into()),
                ..Default::default()
            },
            WebcamConfig {
                zoom: Some(0.5),
                ..Default::default()
            },
            WebcamConfig {
                torch: Some(true),
                ..Default::default()
            },
        ] {
            assert!(b.configure_webcam(PHONE_ID, bad).await.is_err());
        }
        assert_eq!(phone(&b).await.webcam_settings.rotation, 90);
        assert!(b
            .configure_webcam(TABLET_ID, WebcamConfig::default())
            .await
            .is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn more_than_two_cameras_are_chosen_by_id() {
        let (b, _rx) = backend(
            WebcamSetupState::Ready,
            SetupResult::Ok,
            StartResult::Streaming,
            4,
        )
        .await;
        let d = phone(&b).await;
        assert_eq!(d.cameras.len(), 4);
        let choices = camera_choices(&d.cameras);
        assert_eq!(choices[2].value, "2");
        b.configure_webcam(
            PHONE_ID,
            WebcamConfig {
                camera: Some(choices[2].value.clone()),
                zoom: Some(4.0),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let s = phone(&b).await.webcam_settings;
        assert_eq!(s.camera, "2");
        // That camera zooms to 2x at most.
        assert!((s.zoom - 2.0).abs() < f64::EPSILON);
    }
}
