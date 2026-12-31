// SPDX-License-Identifier: GPL-3.0-or-later
//! Phone as webcam (Milestone 4.3, ADR-0019): the machine's virtual camera
//! (`WebcamSetupState`, `SetUpWebcam`), the per-phone `Webcam` switch, the
//! camera capture on the shell helper and `WebcamState`.
//!
//! The capture runs while the switch is on, the virtual camera is `ready`
//! and the helper is ready. One phone at a time owns the webcam. The V4L2
//! device is opened with the first capture and stays open, with one fixed
//! format, until the switch goes off: a camera change, a retry and a helper
//! restart only replace the decode stage (`crate::webcam`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tether_i18n::{gettext, gettext_f};
use tether_proto::v1::{self as pb};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};
use zbus::OwnedVariant;

use super::enhance::{opt_bool, opt_str, EnhanceError};
use super::{device_props_changed, lock, DeviceState, Features};
use crate::config::DeviceConfig;
use crate::dbus::dicts::{put, Dict};
use crate::shell::{Helper, HelperError};
use crate::webcam::{self, Decode, DeviceSlot, Orientation, OutputFormat};
use crate::webcam_setup::{self, Probe, Status};

/// Automatic restarts after a failure before staying in `error`.
const MAX_RETRIES: u32 = 3;
/// Delay before such a restart.
const RETRY_DELAY: Duration = Duration::from_secs(3);
/// A capture that streamed this long was a success: later failures get a
/// fresh set of retries.
const STABLE_AFTER: Duration = Duration::from_secs(30);
/// `WebcamSettings` keys.
const SETTING_KEYS: [&str; 5] = ["camera", "rotation", "flip", "torch", "zoom"];

type EResult<T> = Result<T, EnhanceError>;

// ----- the machine's virtual camera ------------------------------------------------------

struct MachineInner {
    /// Whether this build and system can feed a V4L2 device.
    sink: Result<(), String>,
    status: Status,
    /// What the last failed set-up run said.
    last_error: String,
    /// The phone whose capture opened the device.
    holder: Option<String>,
}

/// Daemon-wide webcam state.
pub struct Machine {
    probe: Probe,
    inner: Mutex<MachineInner>,
    /// One set-up run at a time.
    setup_lock: tokio::sync::Mutex<()>,
    /// The open V4L2 device.
    slot: DeviceSlot,
}

impl Default for Machine {
    fn default() -> Self {
        let sink = Err(gettext("The virtual camera was not checked yet"));
        let probe = Probe::default();
        Self {
            inner: Mutex::new(MachineInner {
                status: webcam_setup::detect(&probe, &sink, "", ""),
                sink,
                last_error: String::new(),
                holder: None,
            }),
            probe,
            setup_lock: tokio::sync::Mutex::new(()),
            slot: DeviceSlot::default(),
        }
    }
}

impl Machine {
    /// `WebcamSetupState` and friends, as last read.
    pub fn status(&self) -> Status {
        lock(&self.inner).status.clone()
    }
}

// ----- per-device state --------------------------------------------------------------------

struct Session {
    id: String,
    cancel: CancellationToken,
    helper: Arc<Helper>,
    /// `WebcamSettings.camera` this capture was started with.
    camera: String,
    orientation: Arc<Orientation>,
}

/// `WebcamInfo`.
#[derive(Clone, Debug, PartialEq)]
struct Info {
    camera: String,
    facing: &'static str,
    width: u32,
    height: u32,
    fps: u32,
    out: OutputFormat,
    decoder: String,
}

/// The retry budget of one phone's webcam.
#[derive(Debug, Default, PartialEq, Eq)]
struct Attempts {
    failures: u32,
    /// A failure that retrying cannot fix (the camera is disabled).
    blocked: bool,
}

impl Attempts {
    /// A failure; `true` = try again after [`RETRY_DELAY`].
    fn failed(&mut self, retryable: bool) -> bool {
        self.failures += 1;
        if !retryable {
            self.blocked = true;
        }
        !self.exhausted()
    }

    /// Stay in `error` until the switch is toggled or the helper is new.
    fn exhausted(&self) -> bool {
        self.blocked || self.failures > MAX_RETRIES
    }
}

/// Webcam state of one device.
#[derive(Default)]
pub struct WebcamState {
    /// `WebcamState` (`None` before the first refresh).
    pub state: Option<&'static str>,
    /// `WebcamDetail`.
    pub detail: String,
    info: Option<Info>,
    /// `Cameras`: the last list the helper sent.
    cameras: Vec<pb::CameraInfo>,
    /// The list was read from the running helper.
    cameras_fresh: bool,
    /// Where the list is cached.
    cache: Option<PathBuf>,
    /// `WebcamSettings.torch` (not stored; off whenever the switch is used).
    torch: bool,
    session: Option<Session>,
    gen: u64,
    attempts: Attempts,
    streaming_since: Option<Instant>,
}

impl WebcamState {
    /// State of a device whose cache directory is `cache_dir`, with the
    /// camera list of the last session.
    pub fn load(cache_dir: &Path) -> Self {
        let cache = cache_dir.join("cameras.json");
        let cameras = std::fs::read_to_string(&cache)
            .ok()
            .and_then(|text| cameras_from_json(&text))
            .unwrap_or_default();
        Self {
            cameras,
            cache: Some(cache),
            ..Default::default()
        }
    }
}

fn cameras_to_json(cameras: &[pb::CameraInfo]) -> String {
    let list: Vec<serde_json::Value> = cameras
        .iter()
        .map(|c| {
            serde_json::json!({
                "id": c.id,
                "facing": c.facing,
                "sensor_orientation": c.sensor_orientation,
                "sizes": c.sizes.iter().map(|s| [s.width, s.height]).collect::<Vec<_>>(),
                "fps": c.fps,
                "torch": c.torch,
                "max_zoom": c.max_zoom,
            })
        })
        .collect();
    serde_json::Value::Array(list).to_string()
}

fn cameras_from_json(text: &str) -> Option<Vec<pb::CameraInfo>> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let num = |v: &serde_json::Value| v.as_u64().and_then(|n| u32::try_from(n).ok());
    value
        .as_array()?
        .iter()
        .map(|c| {
            Some(pb::CameraInfo {
                id: c.get("id")?.as_str()?.to_string(),
                facing: c.get("facing")?.as_i64()? as i32,
                sensor_orientation: num(c.get("sensor_orientation")?)?,
                sizes: c
                    .get("sizes")?
                    .as_array()?
                    .iter()
                    .filter_map(|s| {
                        Some(pb::CameraSize {
                            width: num(s.get(0)?)?,
                            height: num(s.get(1)?)?,
                        })
                    })
                    .collect(),
                fps: c.get("fps")?.as_array()?.iter().filter_map(num).collect(),
                torch: c.get("torch")?.as_bool()?,
                max_zoom: c.get("max_zoom")?.as_f64()? as f32,
            })
        })
        .collect()
}

/// `Cameras` entry.
fn camera_dict(c: &pb::CameraInfo) -> Dict {
    let mut m = Dict::new();
    put(&mut m, "id", c.id.clone());
    put(&mut m, "facing", webcam::facing_name(c.facing));
    put(&mut m, "sensor_orientation", c.sensor_orientation);
    let sizes: Vec<(u32, u32)> = c.sizes.iter().map(|s| (s.width, s.height)).collect();
    put(&mut m, "sizes", sizes);
    put(&mut m, "fps", c.fps.clone());
    put(&mut m, "torch", c.torch);
    put(&mut m, "max_zoom", f64::from(c.max_zoom.max(1.0)));
    m
}

/// What should be happening, from plain inputs.
#[derive(Debug, PartialEq, Eq)]
enum Want {
    /// Not capturing, with the state and detail to show. `keep_device`:
    /// the V4L2 device stays open (the capture is expected back).
    Stop {
        state: &'static str,
        detail: String,
        keep_device: bool,
    },
    /// Capturing.
    Run,
}

fn want(
    setup: &Status,
    switched_on: bool,
    other_owner: bool,
    helper_abilities: Option<&[String]>,
) -> Want {
    let stop = |state: &'static str, detail: &str, keep_device: bool| Want::Stop {
        state,
        detail: detail.to_string(),
        keep_device,
    };
    if setup.state == "unsupported" {
        return stop("unsupported", &setup.detail, false);
    }
    if !switched_on {
        return stop("off", "", false);
    }
    if other_owner {
        return stop("off", &gettext("Another phone is the webcam"), false);
    }
    if setup.state != "ready" {
        return stop("off", &gettext("Set up the virtual camera first"), false);
    }
    let Some(abilities) = helper_abilities else {
        return stop(
            "off",
            &gettext("Waiting for the enhanced tier (the phone's helper is not running)"),
            true,
        );
    };
    if !abilities.iter().any(|a| a == "camera") {
        return stop(
            "unsupported",
            &gettext("The camera of this phone cannot be opened through adb"),
            false,
        );
    }
    Want::Run
}

/// The `CameraStart` for the stored settings: the listed size and rate
/// closest to the device format when the camera list is known, else the
/// device format itself (the helper then picks).
fn camera_start(
    settings: &DeviceConfig,
    torch: bool,
    cameras: &[pb::CameraInfo],
    format: OutputFormat,
) -> pb::CameraStart {
    let selector = settings.webcam_camera.trim();
    let (device_camera, facing) = match selector {
        "front" => (String::new(), pb::CameraFacing::Front),
        "" | "back" => (String::new(), pb::CameraFacing::Back),
        id => (id.to_string(), pb::CameraFacing::Unspecified),
    };
    let known = webcam::pick_camera(
        cameras,
        if selector.is_empty() {
            "back"
        } else {
            selector
        },
    );
    let (width, height) = known
        .and_then(|c| webcam::choose_size(&c.sizes, format.width, format.height))
        .unwrap_or((format.width, format.height));
    let fps = known
        .map(|c| webcam::choose_fps(&c.fps, format.fps))
        .unwrap_or(format.fps);
    pb::CameraStart {
        device_camera,
        facing: facing as i32,
        width,
        height,
        fps,
        codec: pb::VideoCodec::H264 as i32,
        bitrate: 0,
        torch,
        zoom: settings.webcam_zoom as f32,
        ..Default::default()
    }
}

/// What to show for a `CameraEnded` reason (or a refused `CameraStart`),
/// and whether trying again can help.
fn ended_detail(reason: &str) -> (String, bool) {
    let code = reason.split(':').next().unwrap_or_default().trim();
    match code {
        "camera_disabled" => (
            gettext("The camera is switched off on the phone (privacy switch or device policy)"),
            false,
        ),
        "camera_disconnected" | "busy" => (gettext("The camera is in use on the phone"), true),
        "not_found" => (gettext("The phone does not have the chosen camera"), false),
        _ => (
            // Translators: {reason} is a short code from the phone, such as encoder_error.
            gettext_f(
                "The phone stopped the camera ({reason})",
                &[("reason", &reason)],
            ),
            true,
        ),
    }
}

/// The keys of a `ConfigureWebcam` call.
#[derive(Debug, Default, PartialEq)]
struct Changes {
    camera: Option<String>,
    rotation: Option<u32>,
    flip: Option<bool>,
    torch: Option<bool>,
    zoom: Option<f64>,
}

fn opt_number(options: &HashMap<String, OwnedVariant>, key: &str) -> EResult<Option<f64>> {
    let Some(v) = options.get(key) else {
        return Ok(None);
    };
    f64::try_from(v)
        .ok()
        .or_else(|| u32::try_from(v).ok().map(f64::from))
        .or_else(|| i32::try_from(v).ok().map(f64::from))
        .or_else(|| u64::try_from(v).ok().map(|n| n as f64))
        .or_else(|| i64::try_from(v).ok().map(|n| n as f64))
        .map(Some)
        .ok_or_else(|| EnhanceError::InvalidArgs(format!("option {key} must be a number")))
}

/// Check a `ConfigureWebcam` dictionary. `cameras` is the phone's camera
/// list if known (a Camera2 id must then be in it).
fn parse_settings(
    settings: &HashMap<String, OwnedVariant>,
    cameras: &[pb::CameraInfo],
) -> EResult<Changes> {
    let bad = |text: String| Err(EnhanceError::InvalidArgs(text));
    if let Some(key) = settings
        .keys()
        .find(|k| !SETTING_KEYS.contains(&k.as_str()))
    {
        return bad(format!("unknown webcam setting {key:?}"));
    }
    let camera = match opt_str(settings, "camera")? {
        None => None,
        Some(c) => {
            let c = c.trim().to_string();
            if c.is_empty() || c.len() > 64 {
                return bad("camera must be front, back or a camera id".into());
            }
            let named = matches!(c.as_str(), "front" | "back");
            if !cameras.is_empty() && webcam::pick_camera(cameras, &c).is_none() {
                return bad(if named {
                    format!("this phone has no {c} camera")
                } else {
                    format!("this phone has no camera {c:?}")
                });
            }
            Some(c)
        }
    };
    let rotation = match opt_number(settings, "rotation")? {
        None => None,
        Some(r) if [0.0, 90.0, 180.0, 270.0].contains(&r) => Some(r as u32),
        Some(_) => return bad("rotation must be 0, 90, 180 or 270".into()),
    };
    let zoom = match opt_number(settings, "zoom")? {
        None => None,
        Some(z) if z.is_finite() && (1.0..=100.0).contains(&z) => Some(z),
        Some(_) => return bad("zoom must be 1.0 or more".into()),
    };
    Ok(Changes {
        camera,
        rotation,
        flip: opt_bool(settings, "flip")?,
        torch: opt_bool(settings, "torch")?,
        zoom,
    })
}

/// [`Features::webcam_refresh`] behind a named future type: the refresh
/// schedules its own retries, which an `async fn` cannot express directly.
fn refresh_boxed(
    features: Arc<Features>,
    dev: Arc<DeviceState>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move { features.webcam_refresh(&dev).await })
}

/// What the reading task tells the feature layer.
enum Progress {
    Streaming(pb::CameraMeta, String),
    NeedKeyframe,
}

impl Features {
    // ----- the machine's virtual camera ------------------------------------------------------

    /// Find out whether a V4L2 device can be fed and read the machine's
    /// state. Called once at start, before the D-Bus objects are exported.
    pub async fn webcam_init(&self) {
        let sink = tokio::task::spawn_blocking(webcam::sink_available)
            .await
            .unwrap_or_else(|e| Err(format!("GStreamer: {e}")));
        lock(&self.webcam.inner).sink = sink;
        let (_, now) = self.webcam_detect();
        info!(
            "webcam: {}{}{}",
            now.state,
            if now.device.is_empty() {
                String::new()
            } else {
                format!(" ({})", now.device)
            },
            if now.detail.is_empty() {
                String::new()
            } else {
                format!(": {}", now.detail)
            }
        );
    }

    /// Read the machine's state again; the status before and after.
    fn webcam_detect(&self) -> (Status, Status) {
        let configured = self.ctx.config.get().webcam_device;
        let mut inner = lock(&self.webcam.inner);
        let now = webcam_setup::detect(
            &self.webcam.probe,
            &inner.sink,
            &configured,
            &inner.last_error,
        );
        let before = std::mem::replace(&mut inner.status, now.clone());
        (before, now)
    }

    /// `WebcamOwner`: the phone whose `Webcam` switch is on.
    pub fn webcam_owner(&self) -> String {
        let cfg = self.ctx.config.get();
        cfg.devices
            .iter()
            .filter(|(_, d)| d.webcam)
            .map(|(id, _)| id)
            // A phone that was unpaired no longer counts.
            .find(|id| self.ctx.core.device(id).is_some_and(|d| d.paired))
            .cloned()
            .unwrap_or_default()
    }

    async fn webcam_emit_setup(&self, before: &Status, now: &Status) {
        let Some(iface) = self.daemon_iface().await else {
            return;
        };
        let g = iface.get().await;
        let em = iface.signal_emitter();
        let mut results = Vec::new();
        if before.state != now.state {
            info!(
                "WebcamSetupState = {}{}",
                now.state,
                if now.detail.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", now.detail)
                }
            );
            results.push(g.webcam_setup_state_changed(em).await);
        }
        if before.detail != now.detail {
            results.push(g.webcam_setup_detail_changed(em).await);
        }
        if before.device != now.device {
            results.push(g.webcam_device_changed(em).await);
        }
        if before.persistent != now.persistent {
            results.push(g.webcam_persistent_changed(em).await);
        }
        for e in results.into_iter().filter_map(Result::err) {
            warn!("PropertiesChanged (webcam set-up): {e}");
        }
    }

    async fn webcam_emit_owner(&self) {
        if let Some(iface) = self.daemon_iface().await {
            let g = iface.get().await;
            if let Err(e) = g.webcam_owner_changed(iface.signal_emitter()).await {
                warn!("PropertiesChanged WebcamOwner: {e}");
            }
        }
    }

    async fn webcam_refresh_all(self: &Arc<Self>) {
        let devices: Vec<Arc<DeviceState>> = lock(&self.devices).values().cloned().collect();
        for dev in devices {
            self.webcam_refresh(&dev).await;
        }
    }

    /// `RefreshWebcamSetup`: read the machine's state again and act on it.
    pub async fn webcam_refresh_setup(self: &Arc<Self>) {
        let (before, now) = self.webcam_detect();
        self.webcam_emit_setup(&before, &now).await;
        self.webcam_refresh_all().await;
    }

    /// `SetUpWebcam`: run the set-up script as root and read the state again.
    pub async fn set_up_webcam(self: &Arc<Self>, action: &str) -> EResult<()> {
        if !webcam_setup::ACTIONS.contains(&action) {
            return Err(EnhanceError::InvalidArgs(format!(
                "action must be one of {}",
                webcam_setup::ACTIONS.join(", ")
            )));
        }
        if let Err(why) = lock(&self.webcam.inner).sink.clone() {
            return Err(EnhanceError::NotSupported(why));
        }
        let _g = self.webcam.setup_lock.lock().await;
        info!("webcam set-up: {action}");
        let launcher = webcam_setup::launcher(webcam_setup::no_new_privs());
        let result = webcam_setup::run_setup(&launcher, &webcam_setup::script_path(), action).await;
        match &result {
            Ok(line) => {
                info!("webcam set-up {action} finished: {line}");
                lock(&self.webcam.inner).last_error.clear();
            }
            Err(e) => {
                warn!("webcam set-up {action} failed: {e}");
                // A dismissed prompt is not a state of the machine.
                lock(&self.webcam.inner).last_error = if e == "cancelled" {
                    String::new()
                } else {
                    e.clone()
                };
            }
        }
        drop(_g);
        self.webcam_refresh_setup().await;
        result.map(|_| ()).map_err(EnhanceError::Failed)
    }

    /// Close the V4L2 device (daemon exit).
    pub fn webcam_shutdown(&self) {
        webcam::release(&self.webcam.slot);
    }

    // ----- D-Bus getters -------------------------------------------------------------------------

    /// `Webcam`.
    pub fn webcam_enabled(&self, id: &str) -> bool {
        self.ctx.config.get().device(id).webcam
    }

    /// `WebcamState` and `WebcamDetail`.
    pub fn webcam_published(&self, id: &str) -> (&'static str, String) {
        if let Some(dev) = self.device_if_open(id) {
            let st = lock(&dev.webcam);
            if let Some(state) = st.state {
                return (state, st.detail.clone());
            }
        }
        let setup = self.webcam.status();
        if setup.state == "unsupported" {
            ("unsupported", setup.detail)
        } else {
            ("off", String::new())
        }
    }

    /// `WebcamInfo` (empty unless streaming).
    pub fn webcam_info(&self, id: &str) -> Dict {
        let mut m = Dict::new();
        let info = self
            .device_if_open(id)
            .and_then(|dev| lock(&dev.webcam).info.clone());
        if let Some(i) = info {
            put(&mut m, "camera", i.camera);
            put(&mut m, "facing", i.facing);
            put(&mut m, "width", i.width);
            put(&mut m, "height", i.height);
            put(&mut m, "fps", i.fps);
            put(&mut m, "out_width", i.out.width);
            put(&mut m, "out_height", i.out.height);
            put(&mut m, "out_fps", i.out.fps);
            put(&mut m, "decoder", i.decoder);
        }
        m
    }

    /// `Cameras`.
    pub fn webcam_cameras(&self, id: &str) -> Vec<Dict> {
        self.device_if_open(id)
            .map(|dev| lock(&dev.webcam).cameras.iter().map(camera_dict).collect())
            .unwrap_or_default()
    }

    /// `WebcamSettings`.
    pub fn webcam_settings(&self, id: &str) -> Dict {
        let dc = self.ctx.config.get().device(id);
        let torch = self
            .device_if_open(id)
            .is_some_and(|dev| lock(&dev.webcam).torch);
        let mut m = Dict::new();
        put(&mut m, "camera", dc.webcam_camera);
        put(&mut m, "rotation", dc.webcam_rotation);
        put(&mut m, "flip", dc.webcam_flip);
        put(&mut m, "torch", torch);
        put(&mut m, "zoom", dc.webcam_zoom);
        m
    }

    // ----- the switch and its settings -------------------------------------------------------------

    /// Set `Webcam` (persisted per device) and act on it in the background.
    /// Fails with `busy` while another phone owns the webcam.
    pub fn set_webcam(self: &Arc<Self>, dev: &Arc<DeviceState>, on: bool) -> EResult<()> {
        if on {
            let owner = self.webcam_owner();
            if !owner.is_empty() && owner != dev.id {
                return Err(EnhanceError::Failed("busy".into()));
            }
        }
        let id = dev.id.clone();
        self.ctx
            .config
            .update(|c| c.devices.entry(id).or_default().webcam = on);
        info!(
            "webcam of {} switched {}",
            &dev.id[..8],
            if on { "on" } else { "off" }
        );
        let torch_was_on = {
            let mut st = lock(&dev.webcam);
            st.attempts = Attempts::default();
            std::mem::take(&mut st.torch)
        };
        let me = self.clone();
        let dev = dev.clone();
        // The capture start can take seconds; the property changes at once.
        tokio::spawn(async move {
            me.webcam_emit_owner().await;
            if torch_was_on {
                device_props_changed!(me, &dev.id, webcam_settings_changed);
            }
            if on {
                // The module may have been loaded since the last look.
                let (before, now) = me.webcam_detect();
                me.webcam_emit_setup(&before, &now).await;
            }
            me.webcam_refresh(&dev).await;
        });
        Ok(())
    }

    /// Forget earlier failures and the camera list (new helper).
    pub fn webcam_reset(&self, dev: &DeviceState) {
        let mut st = lock(&dev.webcam);
        st.attempts = Attempts::default();
        st.cameras_fresh = false;
    }

    /// `ConfigureWebcam`: change settings; a running webcam follows at once.
    pub async fn configure_webcam(
        self: &Arc<Self>,
        dev: &Arc<DeviceState>,
        settings: &HashMap<String, OwnedVariant>,
    ) -> EResult<()> {
        let cameras = lock(&dev.webcam).cameras.clone();
        let changes = parse_settings(settings, &cameras)?;
        let id = dev.id.clone();
        self.ctx.config.update(|c| {
            let d = c.devices.entry(id).or_default();
            if let Some(camera) = &changes.camera {
                d.webcam_camera = camera.clone();
            }
            if let Some(rotation) = changes.rotation {
                d.webcam_rotation = rotation;
            }
            if let Some(flip) = changes.flip {
                d.webcam_flip = flip;
            }
            if let Some(zoom) = changes.zoom {
                d.webcam_zoom = zoom;
            }
        });
        let dc = self.ctx.config.get().device(&dev.id);
        let (running, camera_changed) = {
            let mut st = lock(&dev.webcam);
            if let Some(torch) = changes.torch {
                st.torch = torch;
            }
            match &st.session {
                Some(s) => {
                    s.orientation.set(dc.webcam_rotation, dc.webcam_flip);
                    (
                        Some((s.helper.clone(), s.id.clone())),
                        s.camera != dc.webcam_camera,
                    )
                }
                None => (None, false),
            }
        };
        device_props_changed!(self, &dev.id, webcam_settings_changed);
        if camera_changed {
            // A user's choice gets a fresh set of attempts.
            lock(&dev.webcam).attempts = Attempts::default();
            let me = self.clone();
            let dev = dev.clone();
            tokio::spawn(async move { me.webcam_refresh(&dev).await });
        } else if let Some((helper, camera_id)) = running {
            if changes.torch.is_some() || changes.zoom.is_some() {
                let sent = helper.configure_camera(pb::CameraConfigure {
                    camera_id,
                    has_torch: changes.torch.is_some(),
                    torch: changes.torch.unwrap_or(false),
                    zoom: changes.zoom.map(|z| z as f32).unwrap_or(0.0),
                    ..Default::default()
                });
                if let Err(e) = sent {
                    debug!("CameraConfigure for {}: {e}", &dev.id[..8]);
                }
            }
        }
        Ok(())
    }

    // ----- the capture ---------------------------------------------------------------------------

    async fn webcam_publish(&self, dev: &Arc<DeviceState>, state: &'static str, detail: &str) {
        let (state_changed, detail_changed, info_changed) = {
            let mut st = lock(&dev.webcam);
            let s = st.state != Some(state);
            let d = st.detail != detail;
            st.state = Some(state);
            st.detail = detail.to_string();
            // `WebcamInfo` exists only while streaming.
            let i = state != "streaming" && st.info.take().is_some();
            (s, d, i)
        };
        if state_changed {
            info!(
                "WebcamState of {} = {state}{}",
                &dev.id[..8],
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(" ({detail})")
                }
            );
            device_props_changed!(self, &dev.id, webcam_state_changed);
        }
        if detail_changed {
            device_props_changed!(self, &dev.id, webcam_detail_changed);
        }
        if info_changed {
            device_props_changed!(self, &dev.id, webcam_info_changed);
        }
    }

    fn webcam_stop_session(&self, dev: &DeviceState) {
        let session = {
            let mut st = lock(&dev.webcam);
            st.streaming_since = None;
            st.session.take()
        };
        if let Some(s) = session {
            debug!("stopping camera capture {} of {}", s.id, &dev.id[..8]);
            s.cancel.cancel();
            s.helper.stop_camera(&s.id);
        }
    }

    /// Close the V4L2 device if this phone's capture opened it.
    fn webcam_release_device(&self, dev: &DeviceState) {
        let ours = {
            let mut inner = lock(&self.webcam.inner);
            if inner.holder.as_deref() == Some(dev.id.as_str()) {
                inner.holder = None;
                true
            } else {
                false
            }
        };
        if ours {
            webcam::release(&self.webcam.slot);
        }
    }

    /// Read the camera list from the helper and cache it.
    async fn webcam_fetch_cameras(&self, dev: &Arc<DeviceState>, helper: &Helper) {
        let list = match helper.list_cameras().await {
            Ok(list) => list,
            Err(e) => {
                debug!("camera list of {}: {e}", &dev.id[..8]);
                return;
            }
        };
        let (changed, cache) = {
            let mut st = lock(&dev.webcam);
            st.cameras_fresh = true;
            let changed = st.cameras != list;
            st.cameras = list.clone();
            (changed, st.cache.clone())
        };
        if !changed {
            return;
        }
        info!(
            "{} has {} camera(s): {}",
            &dev.id[..8],
            list.len(),
            list.iter()
                .map(|c| format!("{} {}", c.id, webcam::facing_name(c.facing)))
                .collect::<Vec<_>>()
                .join(", ")
        );
        if let Some(path) = cache {
            if let Err(e) = std::fs::write(&path, cameras_to_json(&list)) {
                debug!("cannot write {}: {e}", path.display());
            }
        }
        device_props_changed!(self, &dev.id, cameras_changed);
    }

    /// Start or stop the capture according to the switch, the virtual
    /// camera and the helper, and publish `WebcamState`.
    pub async fn webcam_refresh(self: &Arc<Self>, dev: &Arc<DeviceState>) {
        let _g = dev.webcam_lock.lock().await;
        let cfg = self.ctx.config.get();
        let dc = cfg.device(&dev.id);
        let helper = self.enhance_helper(dev).ok();
        let abilities = helper.as_ref().and_then(|h| h.hello()).map(|h| h.abilities);
        if let Some(h) = helper.as_ref().filter(|h| h.has_ability("camera")) {
            if !lock(&dev.webcam).cameras_fresh {
                self.webcam_fetch_cameras(dev, h).await;
            }
        }
        let setup = self.webcam.status();
        let owner = self.webcam_owner();
        let other_owner = !owner.is_empty() && owner != dev.id;
        match want(&setup, dc.webcam, other_owner, abilities.as_deref()) {
            Want::Stop {
                state,
                detail,
                keep_device,
            } => {
                self.webcam_stop_session(dev);
                if !keep_device {
                    self.webcam_release_device(dev);
                }
                self.webcam_publish(dev, state, &detail).await;
                return;
            }
            Want::Run => {}
        }
        let Some(helper) = helper else {
            return;
        };
        {
            let st = lock(&dev.webcam);
            // Already capturing on this helper with this camera.
            if st
                .session
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(&s.helper, &helper) && s.camera == dc.webcam_camera)
            {
                return;
            }
            // Gave up; a toggle or a new helper tries again.
            if st.attempts.exhausted() {
                return;
            }
        }
        // A session on a helper that was replaced, or with another camera.
        self.webcam_stop_session(dev);
        self.webcam_publish(dev, "starting", "").await;
        let format = webcam::output_format(&cfg.webcam_size, cfg.webcam_fps);
        let (cameras, torch) = {
            let st = lock(&dev.webcam);
            (st.cameras.clone(), st.torch)
        };
        let start = camera_start(&dc, torch, &cameras, format);
        debug!(
            "camera start for {}: {:?} {}x{} at {} fps",
            &dev.id[..8],
            dc.webcam_camera,
            start.width,
            start.height,
            start.fps
        );
        // The capture that was just stopped may take a moment to let go.
        let mut started = helper.start_camera(start.clone()).await;
        for _ in 0..5 {
            match &started {
                Err(HelperError::Refused(code)) if code.starts_with("busy") => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    started = helper.start_camera(start.clone()).await;
                }
                _ => break,
            }
        }
        let (id, stream) = match started {
            Ok(v) => v,
            Err(e) => {
                drop(_g);
                let (detail, retryable) = match &e {
                    HelperError::Refused(code)
                        if [
                            "camera_disabled",
                            "camera_disconnected",
                            "busy",
                            "not_found",
                        ]
                        .iter()
                        .any(|c| code.starts_with(c)) =>
                    {
                        ended_detail(code)
                    }
                    _ => (
                        gettext_f(
                            "The phone could not start the camera: {error}",
                            &[("error", &e)],
                        ),
                        true,
                    ),
                };
                self.webcam_failed(dev, &detail, retryable).await;
                return;
            }
        };
        let cancel = CancellationToken::new();
        let orientation = Arc::new(Orientation::new(dc.webcam_rotation, dc.webcam_flip));
        let gen = {
            let mut st = lock(&dev.webcam);
            st.gen += 1;
            st.streaming_since = None;
            st.session = Some(Session {
                id: id.clone(),
                cancel: cancel.clone(),
                helper: helper.clone(),
                camera: dc.webcam_camera.clone(),
                orientation: orientation.clone(),
            });
            st.gen
        };
        lock(&self.webcam.inner).holder = Some(dev.id.clone());
        debug!("camera capture {id} of {} started", &dev.id[..8]);
        let decode = Decode::new(
            self.webcam.slot.clone(),
            setup.device.clone(),
            format,
            orientation,
        );
        let me = self.clone();
        let dev = dev.clone();
        tokio::spawn(async move {
            let (progress_tx, mut progress_rx) = tokio::sync::mpsc::unbounded_channel();
            let announce = {
                let me = me.clone();
                let dev = dev.clone();
                async move {
                    while let Some(progress) = progress_rx.recv().await {
                        let current = {
                            let st = lock(&dev.webcam);
                            st.gen == gen && st.session.is_some()
                        };
                        if !current {
                            break;
                        }
                        match progress {
                            Progress::Streaming(meta, decoder) => {
                                {
                                    let mut st = lock(&dev.webcam);
                                    st.streaming_since = Some(Instant::now());
                                    st.info = Some(Info {
                                        camera: meta.device_camera.clone(),
                                        facing: webcam::facing_name(meta.facing),
                                        width: meta.width,
                                        height: meta.height,
                                        fps: meta.fps,
                                        out: format,
                                        decoder,
                                    });
                                }
                                me.webcam_publish(&dev, "streaming", "").await;
                                device_props_changed!(me, &dev.id, webcam_info_changed);
                            }
                            Progress::NeedKeyframe => {
                                let session = {
                                    let st = lock(&dev.webcam);
                                    st.session
                                        .as_ref()
                                        .map(|s| (s.helper.clone(), s.id.clone()))
                                };
                                if let Some((helper, camera_id)) = session {
                                    let _ = helper.configure_camera(pb::CameraConfigure {
                                        camera_id,
                                        request_keyframe: true,
                                        ..Default::default()
                                    });
                                }
                            }
                        }
                    }
                }
            };
            tokio::spawn(announce);
            let result = tokio::select! {
                _ = cancel.cancelled() => return,
                r = webcam::run(stream, decode, move |ev| {
                    let _ = progress_tx.send(match ev {
                        webcam::Event::Streaming { meta, decoder } => {
                            Progress::Streaming(meta.clone(), decoder.to_string())
                        }
                        webcam::Event::NeedKeyframe => Progress::NeedKeyframe,
                    });
                }) => r,
            };
            // Ended without being asked to.
            let ours = {
                let mut st = lock(&dev.webcam);
                if st.gen == gen && st.session.is_some() {
                    st.session.take()
                } else {
                    None
                }
            };
            if let Some(s) = ours {
                s.helper.stop_camera(&s.id);
                let detail = match result {
                    Ok(()) => gettext("The phone closed the camera stream"),
                    Err(e) => e,
                };
                me.webcam_failed(&dev, &detail, true).await;
            }
        });
    }

    /// Show `error`, and try again a few times.
    async fn webcam_failed(
        self: &Arc<Self>,
        dev: &Arc<DeviceState>,
        detail: &str,
        retryable: bool,
    ) {
        let retry = {
            let mut st = lock(&dev.webcam);
            // It had been working: this is a new problem.
            if st
                .streaming_since
                .take()
                .is_some_and(|t| t.elapsed() >= STABLE_AFTER)
            {
                st.attempts = Attempts::default();
            }
            st.attempts.failed(retryable)
        };
        self.webcam_publish(dev, "error", detail).await;
        if retry {
            let me = self.clone();
            let dev = dev.clone();
            tokio::spawn(async move {
                tokio::time::sleep(RETRY_DELAY).await;
                refresh_boxed(me, dev).await;
            });
        }
    }

    /// `CameraEnded` from the helper (or the helper went away).
    pub async fn webcam_on_ended(self: &Arc<Self>, dev: &Arc<DeviceState>, id: &str, reason: &str) {
        let ours = {
            let mut st = lock(&dev.webcam);
            if st.session.as_ref().is_some_and(|s| s.id == id) {
                st.session.take()
            } else {
                None
            }
        };
        let Some(session) = ours else {
            return;
        };
        info!("camera capture {id} of {} ended ({reason})", &dev.id[..8]);
        session.cancel.cancel();
        if reason == "helper_exited" {
            // The helper's restart brings the capture back; the device stays open.
            refresh_boxed(self.clone(), dev.clone()).await;
        } else {
            let (detail, retryable) = ended_detail(reason);
            self.webcam_failed(dev, &detail, retryable).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abilities(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    fn setup(state: &'static str) -> Status {
        Status {
            state,
            detail: if state == "ready" {
                String::new()
            } else {
                format!("because {state}")
            },
            device: if state == "ready" {
                "/dev/video42".into()
            } else {
                String::new()
            },
            persistent: false,
        }
    }

    fn stopped(w: Want) -> (&'static str, String, bool) {
        match w {
            Want::Stop {
                state,
                detail,
                keep_device,
            } => (state, detail, keep_device),
            Want::Run => panic!("expected a stop"),
        }
    }

    #[test]
    fn capture_decision() {
        let all = abilities(&["mirror.main", "camera"]);
        let ready = setup("ready");
        // A build (or system) without the V4L2 output says so whatever the switch says.
        let (state, detail, keep) = stopped(want(&setup("unsupported"), true, false, Some(&all)));
        assert_eq!(
            (state, detail.as_str(), keep),
            ("unsupported", "because unsupported", false)
        );
        assert_eq!(
            stopped(want(&setup("unsupported"), false, false, None)).0,
            "unsupported"
        );
        // Off.
        assert_eq!(
            stopped(want(&ready, false, false, Some(&all))),
            ("off", String::new(), false)
        );
        // Requested, but the virtual camera is not there yet.
        for state in ["not_installed", "not_loaded", "no_device"] {
            let (s, detail, keep) = stopped(want(&setup(state), true, false, Some(&all)));
            assert_eq!((s, keep), ("off", false));
            assert!(detail.contains("Set up the virtual camera"), "{detail}");
        }
        // Requested, helper away: off with a reason, and the device stays
        // open for when the helper is back.
        let (s, detail, keep) = stopped(want(&ready, true, false, None));
        assert_eq!((s, keep), ("off", true));
        assert!(detail.contains("enhanced tier"));
        // Another phone has it.
        let (s, detail, keep) = stopped(want(&ready, true, true, Some(&all)));
        assert_eq!((s, keep), ("off", false));
        assert!(detail.contains("Another phone"));
        // The helper cannot open cameras.
        let (s, _, keep) = stopped(want(
            &ready,
            true,
            false,
            Some(&abilities(&["mirror.main"])),
        ));
        assert_eq!((s, keep), ("unsupported", false));
        // Everything in place.
        assert_eq!(want(&ready, true, false, Some(&all)), Want::Run);
    }

    #[test]
    fn retries_three_times_then_stays_in_error() {
        let mut a = Attempts::default();
        assert!(!a.exhausted());
        assert!(a.failed(true), "first retry");
        assert!(a.failed(true), "second retry");
        assert!(a.failed(true), "third retry");
        assert!(!a.failed(true), "the fourth failure in a row is final");
        assert!(a.exhausted());
        // A toggle or a new helper starts over.
        a = Attempts::default();
        assert!(a.failed(true));
        // A disabled camera is not retried at all.
        let mut a = Attempts::default();
        assert!(!a.failed(false));
        assert!(a.exhausted());
    }

    #[test]
    fn ended_reasons() {
        let (detail, retry) = ended_detail("camera_disabled");
        assert!(!retry && detail.contains("switched off"));
        let (detail, retry) = ended_detail("camera_disabled: policy");
        assert!(!retry && detail.contains("switched off"));
        let (detail, retry) = ended_detail("camera_disconnected");
        assert!(retry);
        assert_eq!(detail, "The camera is in use on the phone");
        assert!(ended_detail("busy").1);
        assert!(!ended_detail("not_found: camera").1);
        let (detail, retry) = ended_detail("encoder_error");
        assert!(retry && detail.contains("encoder_error"));
    }

    fn camera(
        id: &str,
        facing: pb::CameraFacing,
        sizes: &[(u32, u32)],
        fps: &[u32],
    ) -> pb::CameraInfo {
        pb::CameraInfo {
            id: id.into(),
            facing: facing as i32,
            sensor_orientation: 90,
            sizes: sizes
                .iter()
                .map(|(width, height)| pb::CameraSize {
                    width: *width,
                    height: *height,
                })
                .collect(),
            fps: fps.to_vec(),
            torch: facing == pb::CameraFacing::Back,
            max_zoom: 8.0,
        }
    }

    fn phone_cameras() -> Vec<pb::CameraInfo> {
        vec![
            camera(
                "0",
                pb::CameraFacing::Back,
                &[(3840, 2160), (1920, 1080), (1280, 720), (640, 480)],
                &[15, 24, 30, 60],
            ),
            camera(
                "1",
                pb::CameraFacing::Front,
                &[(1920, 1080), (960, 720)],
                &[24],
            ),
        ]
    }

    #[test]
    fn camera_start_from_settings() {
        let format = OutputFormat::default();
        let cameras = phone_cameras();
        // Defaults: the back camera at the device format.
        let s = camera_start(&DeviceConfig::default(), false, &cameras, format);
        assert_eq!(s.facing, pb::CameraFacing::Back as i32);
        assert!(s.device_camera.is_empty());
        assert_eq!((s.width, s.height, s.fps), (1280, 720, 30));
        assert_eq!(s.codec, pb::VideoCodec::H264 as i32);
        assert!(!s.torch);
        assert_eq!(s.zoom, 1.0);
        // The front camera has no 1280x720: the listed size closest to it.
        let front = DeviceConfig {
            webcam_camera: "front".into(),
            webcam_zoom: 2.0,
            ..Default::default()
        };
        let s = camera_start(&front, true, &cameras, format);
        assert_eq!(s.facing, pb::CameraFacing::Front as i32);
        assert_eq!((s.width, s.height, s.fps), (960, 720, 24));
        assert!(s.torch);
        assert_eq!(s.zoom, 2.0);
        // A Camera2 id.
        let by_id = DeviceConfig {
            webcam_camera: "0".into(),
            ..Default::default()
        };
        let s = camera_start(
            &by_id,
            false,
            &cameras,
            OutputFormat {
                width: 1920,
                height: 1080,
                fps: 60,
            },
        );
        assert_eq!(s.device_camera, "0");
        assert_eq!(s.facing, pb::CameraFacing::Unspecified as i32);
        assert_eq!((s.width, s.height, s.fps), (1920, 1080, 60));
        // No list yet: ask for the device format and let the helper pick.
        let s = camera_start(&front, false, &[], format);
        assert_eq!((s.width, s.height, s.fps), (1280, 720, 30));
    }

    #[test]
    fn settings_parsing() {
        let cameras = phone_cameras();
        let mut o: HashMap<String, OwnedVariant> = HashMap::new();
        assert_eq!(parse_settings(&o, &cameras).unwrap(), Changes::default());
        put(&mut o, "camera", "front".to_string());
        put(&mut o, "rotation", 270u32);
        put(&mut o, "flip", true);
        put(&mut o, "torch", false);
        put(&mut o, "zoom", 2.5f64);
        assert_eq!(
            parse_settings(&o, &cameras).unwrap(),
            Changes {
                camera: Some("front".into()),
                rotation: Some(270),
                flip: Some(true),
                torch: Some(false),
                zoom: Some(2.5),
            }
        );
        // Numbers of other types are accepted.
        let mut n: HashMap<String, OwnedVariant> = HashMap::new();
        put(&mut n, "rotation", 90i32);
        put(&mut n, "zoom", 3u32);
        let c = parse_settings(&n, &cameras).unwrap();
        assert_eq!((c.rotation, c.zoom), (Some(90), Some(3.0)));
        // A Camera2 id must exist once the list is known.
        let mut id: HashMap<String, OwnedVariant> = HashMap::new();
        put(&mut id, "camera", " 1 ".to_string());
        assert_eq!(
            parse_settings(&id, &cameras).unwrap().camera.as_deref(),
            Some("1")
        );
        put(&mut id, "camera", "7".to_string());
        assert!(matches!(
            parse_settings(&id, &cameras),
            Err(EnhanceError::InvalidArgs(_))
        ));
        assert_eq!(
            parse_settings(&id, &[]).unwrap().camera.as_deref(),
            Some("7")
        );
        // A phone without a front camera.
        let mut front: HashMap<String, OwnedVariant> = HashMap::new();
        put(&mut front, "camera", "front".to_string());
        assert!(parse_settings(&front, &cameras[..1]).is_err());
        // Bad values.
        for (key, value) in [
            ("rotation", OwnedVariant::from(45u32)),
            ("rotation", OwnedVariant::from(360u32)),
            ("zoom", OwnedVariant::from(0.5f64)),
            ("zoom", OwnedVariant::from(f64::NAN)),
            ("flip", OwnedVariant::from(1u32)),
            ("torch", OwnedVariant::from(0u32)),
            ("camera", OwnedVariant::from(2u32)),
            ("bitrate", OwnedVariant::from(2u32)),
        ] {
            let mut bad: HashMap<String, OwnedVariant> = HashMap::new();
            bad.insert(key.to_string(), value);
            assert!(
                matches!(
                    parse_settings(&bad, &cameras),
                    Err(EnhanceError::InvalidArgs(_))
                ),
                "{key}"
            );
        }
        let mut empty: HashMap<String, OwnedVariant> = HashMap::new();
        put(&mut empty, "camera", "  ".to_string());
        assert!(parse_settings(&empty, &cameras).is_err());
    }

    #[test]
    fn camera_list_cache_and_dicts() {
        let cameras = phone_cameras();
        let dir = tempfile::tempdir().unwrap();
        assert!(WebcamState::load(dir.path()).cameras.is_empty());
        std::fs::write(dir.path().join("cameras.json"), cameras_to_json(&cameras)).unwrap();
        let st = WebcamState::load(dir.path());
        assert_eq!(st.cameras, cameras);
        assert!(
            !st.cameras_fresh,
            "a cached list is read again from the helper"
        );
        assert!(st.state.is_none() && !st.torch);
        std::fs::write(dir.path().join("cameras.json"), "{ not json").unwrap();
        assert!(WebcamState::load(dir.path()).cameras.is_empty());
        assert!(cameras_from_json("[{\"id\": 3}]").is_none());

        let d = camera_dict(&cameras[0]);
        assert_eq!(<&str>::try_from(&d["id"]).unwrap(), "0");
        assert_eq!(<&str>::try_from(&d["facing"]).unwrap(), "back");
        assert_eq!(u32::try_from(&d["sensor_orientation"]).unwrap(), 90);
        assert!(bool::try_from(&d["torch"]).unwrap());
        assert_eq!(f64::try_from(&d["max_zoom"]).unwrap(), 8.0);
        assert_eq!(d["sizes"].value_signature().to_string(), "a(uu)");
        assert_eq!(d["fps"].value_signature().to_string(), "au");
        // A camera without zoom reports 1.0, never 0.
        let plain = pb::CameraInfo::default();
        assert_eq!(
            f64::try_from(&camera_dict(&plain)["max_zoom"]).unwrap(),
            1.0
        );
    }
}
