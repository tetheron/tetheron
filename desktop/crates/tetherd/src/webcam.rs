// SPDX-License-Identifier: GPL-3.0-or-later
//! Phone as webcam (Milestone 4.3, ADR-0019): reads the helper's CAMERA
//! connection (`CameraMeta`, then H.264 packets; shell.proto) and feeds a
//! v4l2loopback device.
//!
//! Two GStreamer pipelines, so that the device never sees a format change
//! and stays open across captures:
//!
//! * the **output stage** ([`Device`]) holds the V4L2 device for as long as
//!   the webcam switch is on: `appsrc (YUY2, fixed size and rate) !
//!   v4l2sink`. While no capture delivers frames it is fed black frames.
//! * the **decode stage** ([`Decode`]) exists per capture: `appsrc !
//!   h264parse ! <decoder> ! videoconvert ! videoflip ! videoconvert !
//!   videoscale (borders) ! videorate ! video/x-raw,format=YUY2,… !
//!   appsink`, whose frames are handed to the output stage. The decoder is
//!   picked at run time in the order the mirror window uses.
//!
//! The GStreamer part sits behind the cargo feature `webcam`; without it
//! [`sink_available`] fails and nothing is ever opened.

#![cfg_attr(not(feature = "webcam"), allow(dead_code))]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use prost::Message;
use tether_i18n::gettext;
use tether_proto::v1::{self as pb};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Shown as `WebcamSetupDetail` in a build without the `webcam` feature.
#[cfg(not(feature = "webcam"))]
pub fn unsupported_detail() -> String {
    gettext("This build of tetherd has no webcam support (built without the `webcam` feature)")
}

/// Card label of the loopback device the daemon looks for.
pub const CARD_LABEL: &str = "Tether Phone Camera";

/// Largest record accepted on a CAMERA connection.
pub const RECORD_MAX: usize = 16 * 1024 * 1024;
/// Record kinds (shell.proto "CAMERA connection framing").
pub const KIND_META: u8 = 1;
/// A video packet.
pub const KIND_VIDEO: u8 = 2;
/// Packet flag: codec config (SPS/PPS), not a frame.
pub const FLAG_CONFIG: u8 = 1;
/// Packet flag: key frame.
pub const FLAG_KEY: u8 = 2;

/// Output sizes `webcam_size` may name.
pub const SIZES: [(u32, u32); 3] = [(1280, 720), (640, 480), (1920, 1080)];
/// Environment override: a decoder element name tried before all others
/// (shared with the mirror window).
pub const DECODER_ENV: &str = "TETHER_VIDEO_DECODER";
/// Hardware decoders, in order of preference.
pub const HARDWARE_DECODERS: [&str; 3] = ["vah264dec", "nvh264dec", "v4l2slh264dec"];
/// Software decoders, in order of preference.
pub const SOFTWARE_DECODERS: [&str; 2] = ["avdec_h264", "openh264dec"];

/// The format of the V4L2 device (always YUY2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputFormat {
    /// Frame width.
    pub width: u32,
    /// Frame height.
    pub height: u32,
    /// Frames per second.
    pub fps: u32,
}

impl Default for OutputFormat {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fps: 30,
        }
    }
}

/// `WxH` for one of [`SIZES`].
pub fn parse_size(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.trim().split_once(['x', 'X', '×'])?;
    let size = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    SIZES.contains(&size).then_some(size)
}

/// The device format from `webcam_size` and `webcam_fps`; anything unknown
/// falls back to 1280 x 720 at 30 fps.
pub fn output_format(size: &str, fps: u32) -> OutputFormat {
    let d = OutputFormat::default();
    let (width, height) = parse_size(size).unwrap_or((d.width, d.height));
    OutputFormat {
        width,
        height,
        fps: if (5..=60).contains(&fps) { fps } else { d.fps },
    }
}

/// The listed camera size to ask for: the one closest to the output size.
/// Same aspect ratio first, and never larger than the output when a
/// smaller or equal one exists. `None` when the camera lists nothing.
pub fn choose_size(sizes: &[pb::CameraSize], out_w: u32, out_h: u32) -> Option<(u32, u32)> {
    let usable = || sizes.iter().filter(|s| s.width > 0 && s.height > 0);
    let same_aspect = |s: &&pb::CameraSize| {
        u64::from(s.width) * u64::from(out_h) == u64::from(s.height) * u64::from(out_w)
    };
    let fits = |s: &&pb::CameraSize| s.width <= out_w && s.height <= out_h;
    let area = |s: &pb::CameraSize| u64::from(s.width) * u64::from(s.height);
    let pick = usable()
        .filter(same_aspect)
        .filter(fits)
        .max_by_key(|s| area(s))
        .or_else(|| usable().filter(fits).max_by_key(|s| area(s)))
        .or_else(|| usable().filter(same_aspect).min_by_key(|s| area(s)))
        .or_else(|| usable().min_by_key(|s| area(s)))?;
    Some((pick.width, pick.height))
}

/// The listed frame rate closest to `want` (the lower one on a tie);
/// `want` itself when the camera lists none.
pub fn choose_fps(listed: &[u32], want: u32) -> u32 {
    listed
        .iter()
        .copied()
        .filter(|f| *f > 0)
        .min_by_key(|f| (f.abs_diff(want), *f))
        .unwrap_or(want)
}

/// D-Bus name of a `CameraFacing`.
pub fn facing_name(facing: i32) -> &'static str {
    match pb::CameraFacing::try_from(facing) {
        Ok(pb::CameraFacing::Front) => "front",
        Ok(pb::CameraFacing::Back) => "back",
        Ok(pb::CameraFacing::External) => "external",
        _ => "",
    }
}

/// The camera a `WebcamSettings.camera` value (`front`, `back` or a Camera2
/// id) names, if the list has it.
pub fn pick_camera<'a>(
    cameras: &'a [pb::CameraInfo],
    selector: &str,
) -> Option<&'a pb::CameraInfo> {
    match selector {
        "front" | "back" => cameras.iter().find(|c| facing_name(c.facing) == selector),
        id => cameras.iter().find(|c| c.id == id),
    }
}

/// `videoflip`'s `video-direction` for a clockwise rotation followed by a
/// horizontal mirror.
pub fn video_direction(rotation: u32, flip: bool) -> &'static str {
    match (rotation % 360, flip) {
        (90, false) => "90r",
        (180, false) => "180",
        (270, false) => "90l",
        (0, true) => "horiz",
        (90, true) => "ul-lr",
        (180, true) => "vert",
        (270, true) => "ur-ll",
        _ => "identity",
    }
}

/// Rotation and flip of the running capture, shared between the D-Bus side
/// (which changes it) and the decode stage (which applies it).
#[derive(Debug, Default)]
pub struct Orientation(AtomicU32);

impl Orientation {
    /// Start with this rotation (0, 90, 180, 270) and flip.
    pub fn new(rotation: u32, flip: bool) -> Self {
        let o = Self::default();
        o.set(rotation, flip);
        o
    }

    /// Change it; the next frame is turned accordingly.
    pub fn set(&self, rotation: u32, flip: bool) {
        self.0.store(
            (rotation % 360) / 90 + if flip { 4 } else { 0 },
            Ordering::SeqCst,
        );
    }

    /// `(rotation, flip)`.
    pub fn get(&self) -> (u32, bool) {
        let v = self.0.load(Ordering::SeqCst);
        ((v & 3) * 90, v & 4 != 0)
    }
}

/// The order decoders are tried in; `preferred` (the environment override)
/// goes first.
pub fn decoder_order(preferred: Option<&str>) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    if let Some(p) = preferred.map(str::trim).filter(|p| !p.is_empty()) {
        order.push(p.to_owned());
    }
    for name in HARDWARE_DECODERS.iter().chain(SOFTWARE_DECODERS.iter()) {
        if !order.iter().any(|o| o == name) {
            order.push((*name).to_owned());
        }
    }
    order
}

/// Read one `u8 kind, u32 big-endian length, payload` record.
pub async fn read_record<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    r.read_exact(&mut head).await?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > RECORD_MAX {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("camera record of {len} bytes"),
        ));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await?;
    Ok((head[0], payload))
}

/// Split a video record into presentation time (µs), flags and data.
pub fn split_packet(payload: &[u8]) -> Option<(u64, u8, &[u8])> {
    if payload.len() < 9 {
        return None;
    }
    let pts = u64::from_be_bytes(payload[..8].try_into().ok()?);
    Some((pts, payload[8], &payload[9..]))
}

/// Merges codec-config packets into the key frame that follows, so the
/// decoder gets `SPS PPS IDR` in one buffer, and holds frames back until
/// the first key frame.
#[derive(Debug, Default)]
pub struct Assembler {
    config: Vec<u8>,
    started: bool,
}

impl Assembler {
    /// Wait for the next key frame again; the parameter sets are kept.
    pub fn restart(&mut self) {
        self.started = false;
    }

    /// The buffer to decode, if this packet completes one, and whether it
    /// is a key frame.
    pub fn push(&mut self, flags: u8, data: &[u8]) -> Option<(Vec<u8>, bool)> {
        if flags & FLAG_CONFIG != 0 {
            self.config = data.to_vec();
            return None;
        }
        if data.is_empty() {
            return None;
        }
        let key = flags & FLAG_KEY != 0;
        if !self.started {
            if !key {
                return None;
            }
            self.started = true;
        }
        if key && !self.config.is_empty() {
            let mut out = Vec::with_capacity(self.config.len() + data.len());
            out.extend_from_slice(&self.config);
            out.extend_from_slice(data);
            return Some((out, true));
        }
        Some((data.to_vec(), key))
    }
}

/// What a [`Sink`] did with an access unit.
#[derive(Debug, PartialEq, Eq)]
pub enum Pushed {
    /// Queued for decoding.
    Ok,
    /// Dropped: the decoder was replaced and needs a key frame to go on.
    NeedKeyframe,
}

/// What [`run`] reports while it reads.
#[derive(Debug)]
pub enum Event<'a> {
    /// The first frame of a stream went to the decoder.
    Streaming {
        /// What the phone sends.
        meta: &'a pb::CameraMeta,
        /// The decoder element in use.
        decoder: &'a str,
    },
    /// Someone should ask the phone for a key frame.
    NeedKeyframe,
}

/// Where the video goes. Implemented by the GStreamer pipeline, and by a
/// counter in tests.
pub trait Sink: Send + 'static {
    /// A stream begins: build what decodes it (may block). Returns the
    /// decoder's name.
    fn start(&mut self, meta: &pb::CameraMeta) -> Result<String, String>;
    /// One access unit (Annex-B, parameter sets in front of key frames).
    fn push(&mut self, unit: Vec<u8>, key: bool) -> Result<Pushed, String>;
}

/// How long the phone may stay silent before the capture counts as failed.
const SILENCE: Duration = Duration::from_secs(10);

/// Read a CAMERA connection until it ends. `Ok` = the peer closed the stream.
pub async fn run<R, S>(
    mut stream: R,
    sink: S,
    mut event: impl FnMut(Event<'_>),
) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    S: Sink,
{
    let mut sink = Some(sink);
    let mut assembler = Assembler::default();
    let mut current: Option<(pb::CameraMeta, String)> = None;
    let mut announced = false;
    let result = loop {
        let record = match tokio::time::timeout(SILENCE, read_record(&mut stream)).await {
            Err(_) => break Err(gettext("The phone sent no video")),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break Ok(()),
            Ok(Err(e)) => break Err(format!("camera connection: {e}")),
            Ok(Ok(r)) => r,
        };
        match record {
            (KIND_META, payload) => {
                let meta = match pb::CameraMeta::decode(payload.as_slice()) {
                    Ok(m) => m,
                    Err(e) => break Err(format!("bad CameraMeta: {e}")),
                };
                // Building a pipeline blocks (the first start of a hardware
                // decoder can take seconds).
                // The sink is put back after every start.
                let Some(mut s) = sink.take() else {
                    break Err("camera sink is gone".to_string());
                };
                let for_start = meta.clone();
                let started = tokio::task::spawn_blocking(move || {
                    let r = s.start(&for_start);
                    (s, r)
                })
                .await;
                match started {
                    Ok((s, Ok(decoder))) => {
                        sink = Some(s);
                        assembler = Assembler::default();
                        current = Some((meta, decoder));
                        announced = false;
                    }
                    Ok((s, Err(e))) => {
                        sink = Some(s);
                        break Err(e);
                    }
                    Err(e) => break Err(format!("camera pipeline: {e}")),
                }
            }
            (KIND_VIDEO, payload) => {
                let Some((meta, decoder)) = &current else {
                    break Err("camera stream started without CameraMeta".to_string());
                };
                let Some((_pts, flags, data)) = split_packet(&payload) else {
                    break Err("short video packet".to_string());
                };
                let Some((unit, key)) = assembler.push(flags, data) else {
                    continue;
                };
                let Some(s) = sink.as_mut() else {
                    break Err("camera sink is gone".to_string());
                };
                match s.push(unit, key) {
                    Ok(Pushed::Ok) => {
                        if !announced {
                            announced = true;
                            event(Event::Streaming { meta, decoder });
                        }
                    }
                    Ok(Pushed::NeedKeyframe) => {
                        assembler.restart();
                        event(Event::NeedKeyframe);
                    }
                    Err(e) => break Err(e),
                }
            }
            // Unknown record kinds are skipped.
            _ => {}
        }
    };
    // Stopping a pipeline can block for a moment.
    tokio::task::spawn_blocking(move || drop(sink));
    result
}

/// The held V4L2 device, shared between captures (and between the feature
/// layer and the decode stage). `None` = not open.
pub type DeviceSlot = Arc<Mutex<Option<Arc<Device>>>>;

/// Take the device out of its slot and close it (off the async threads:
/// stopping a pipeline can block).
pub fn release(slot: &DeviceSlot) {
    let device = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
    if let Some(d) = device {
        std::thread::spawn(move || drop(d));
    }
}

/// Whether this build and this system can feed a V4L2 device at all.
#[cfg(not(feature = "webcam"))]
pub fn sink_available() -> Result<(), String> {
    Err(unsupported_detail())
}

/// The device of a build without the `webcam` feature: cannot be opened.
#[cfg(not(feature = "webcam"))]
pub struct Device;

/// The decode stage of a build without the `webcam` feature.
#[cfg(not(feature = "webcam"))]
pub struct Decode;

#[cfg(not(feature = "webcam"))]
impl Decode {
    /// Never starts.
    pub fn new(
        _slot: DeviceSlot,
        _path: String,
        _format: OutputFormat,
        _orientation: Arc<Orientation>,
    ) -> Self {
        Self
    }
}

#[cfg(not(feature = "webcam"))]
impl Sink for Decode {
    fn start(&mut self, _meta: &pb::CameraMeta) -> Result<String, String> {
        Err(unsupported_detail())
    }
    fn push(&mut self, _unit: Vec<u8>, _key: bool) -> Result<Pushed, String> {
        Err(unsupported_detail())
    }
}

#[cfg(feature = "webcam")]
pub use gst_out::{sink_available, Decode, Device};

#[cfg(feature = "webcam")]
mod gst_out {
    use super::{
        decoder_order, pb, video_direction, DeviceSlot, Orientation, OutputFormat, Pushed, Sink,
        DECODER_ENV,
    };
    use gst::prelude::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tether_i18n::gettext_f;
    use tracing::{debug, info, warn};

    fn has_factory(name: &str) -> bool {
        gst::ElementFactory::find(name).is_some()
    }

    /// `Ok` when GStreamer starts and has `v4l2sink`.
    pub fn sink_available() -> Result<(), String> {
        gst::init()
            .map_err(|e| gettext_f("GStreamer could not start: {error}", &[("error", &e)]))?;
        if !has_factory("v4l2sink") {
            let package =
                tether_distro::family().what_to_install(tether_distro::Component::GstGood);
            // Translators: {package} is the name of a package, or a description of what to install.
            return Err(gettext_f(
                "The GStreamer V4L2 output is missing (install {package})",
                &[("package", &package)],
            ));
        }
        Ok(())
    }

    fn bus_error(bus: &gst::Bus) -> Option<String> {
        let msg = bus.pop_filtered(&[gst::MessageType::Error])?;
        match msg.view() {
            gst::MessageView::Error(e) => Some(e.error().to_string()),
            _ => None,
        }
    }

    /// What the device format means in caps, before the device has its say.
    fn raw_caps(format: OutputFormat) -> gst::Caps {
        gst::Caps::builder("video/x-raw")
            .field("format", "YUY2")
            .field("width", format.width as i32)
            .field("height", format.height as i32)
            .field("framerate", gst::Fraction::new(format.fps as i32, 1))
            .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
            .build()
    }

    /// The output stage: holds the V4L2 device open with one fixed format.
    pub struct Device {
        pipeline: gst::Pipeline,
        src: gst_app::AppSrc,
        bus: gst::Bus,
        path: String,
        format: OutputFormat,
        /// The complete caps of the frames the device takes.
        caps: gst::Caps,
        last_frame: Arc<Mutex<Instant>>,
        stop: Arc<AtomicBool>,
        standby: Mutex<Option<std::thread::JoinHandle<()>>>,
    }

    impl Device {
        /// Open the loopback device `path` for output.
        pub fn open(path: &str, format: OutputFormat) -> Result<Self, String> {
            super::sink_available()?;
            // The path comes from sysfs (`/dev/video<N>`): nothing to escape.
            let d = Self::build(
                &format!("v4l2sink name=sink device={path} sync=false"),
                format,
                path.to_string(),
            )
            .map_err(|e| {
                // Translators: {path} is a device such as /dev/video10.
                gettext_f(
                    "The virtual camera {path} could not be opened: {error}",
                    &[("path", &path), ("error", &e)],
                )
            })?;
            info!(
                "webcam device {path} open: YUY2 {}x{} at {} fps",
                format.width, format.height, format.fps
            );
            Ok(d)
        }

        /// Build the stage with the given sink description and start it.
        pub fn with_sink(sink: &str, format: OutputFormat) -> Result<Self, String> {
            Self::build(sink, format, String::new())
        }

        fn build(sink: &str, format: OutputFormat, path: String) -> Result<Self, String> {
            gst::init().map_err(|e| format!("GStreamer: {e}"))?;
            // At most two frames wait for a slow consumer; older ones go.
            let desc = format!(
                "appsrc name=src is-live=true format=time do-timestamp=true \
                 max-buffers=2 leaky-type=downstream ! {sink}"
            );
            let pipeline = gst::parse::launch(&desc)
                .map_err(|e| e.to_string())?
                .downcast::<gst::Pipeline>()
                .map_err(|_| "not a pipeline".to_string())?;
            let src = pipeline
                .by_name("src")
                .and_then(|e| e.downcast::<gst_app::AppSrc>().ok())
                .ok_or_else(|| "no appsrc".to_string())?;
            let bus = pipeline.bus().ok_or_else(|| "no bus".to_string())?;
            let fail = |what: &str| {
                let detail = bus_error(&bus).unwrap_or_else(|| what.to_string());
                let _ = pipeline.set_state(gst::State::Null);
                detail
            };
            // The device is opened on the way to READY.
            if pipeline.set_state(gst::State::Ready).is_err() {
                return Err(fail("the device did not open"));
            }
            // `v4l2sink` takes only caps that also say what the device
            // reports for colorimetry and interlacing: ask it, once, and
            // keep that for as long as the device is held.
            let accepted = pipeline
                .by_name("sink")
                .and_then(|sink| sink.static_pad("sink"))
                .map(|pad| pad.query_caps(Some(&raw_caps(format))))
                .unwrap_or_else(|| raw_caps(format));
            if accepted.is_empty() {
                return Err(fail(&format!(
                    "the device does not take YUY2 {}x{} at {} fps",
                    format.width, format.height, format.fps
                )));
            }
            let mut caps = accepted;
            caps.fixate();
            debug!("webcam device caps: {caps}");
            src.set_caps(Some(&caps));
            if pipeline.set_state(gst::State::Playing).is_err() {
                return Err(fail("the output did not start"));
            }
            let last_frame = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1)));
            let stop = Arc::new(AtomicBool::new(false));
            let standby = {
                let src = src.clone();
                let last_frame = last_frame.clone();
                let stop = stop.clone();
                let interval = Duration::from_millis(1000 / u64::from(format.fps.max(1)));
                // Black in YUY2: Y = 16, U = V = 128.
                let black: Vec<u8> = [16u8, 128]
                    .iter()
                    .copied()
                    .cycle()
                    .take(format.width as usize * format.height as usize * 2)
                    .collect();
                let black = gst::Buffer::from_slice(black);
                std::thread::Builder::new()
                    .name("webcam-standby".into())
                    .spawn(move || {
                        while !stop.load(Ordering::SeqCst) {
                            std::thread::sleep(interval);
                            let idle = last_frame
                                .lock()
                                .map(|t| t.elapsed())
                                .unwrap_or(Duration::ZERO);
                            // No picture from a phone: consumers still get frames.
                            if idle > interval * 4 && src.push_buffer(black.copy()).is_err() {
                                break;
                            }
                        }
                    })
                    .map_err(|e| format!("standby thread: {e}"))?
            };
            Ok(Self {
                pipeline,
                src,
                bus,
                path,
                format,
                caps,
                last_frame,
                stop,
                standby: Mutex::new(Some(standby)),
            })
        }

        /// The device node (empty for a test sink).
        pub fn path(&self) -> &str {
            &self.path
        }

        /// The format the device was opened with.
        pub fn format(&self) -> OutputFormat {
            self.format
        }

        /// An error the output stage reported since the last call.
        pub fn error(&self) -> Option<String> {
            bus_error(&self.bus)
        }

        /// Hand one finished frame (already in the device format) to the device.
        fn push_frame(&self, buffer: gst::Buffer) {
            if let Ok(mut t) = self.last_frame.lock() {
                *t = Instant::now();
            }
            let _ = self.src.push_buffer(buffer);
        }

        #[cfg(test)]
        pub(super) fn pipeline(&self) -> &gst::Pipeline {
            &self.pipeline
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(t) = self.standby.lock().ok().and_then(|mut t| t.take()) {
                let _ = t.join();
            }
            let _ = self.pipeline.set_state(gst::State::Null);
            if !self.path.is_empty() {
                info!("webcam device {} closed", self.path);
            }
        }
    }

    struct Stage {
        pipeline: gst::Pipeline,
        src: gst_app::AppSrc,
        bus: gst::Bus,
        flip: Option<gst::Element>,
        decoder: String,
        frames: Arc<AtomicU64>,
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            let _ = self.pipeline.set_state(gst::State::Null);
        }
    }

    /// The decode stage of one capture; opens the device on first use.
    pub struct Decode {
        slot: DeviceSlot,
        path: String,
        format: OutputFormat,
        orientation: Arc<Orientation>,
        applied: (u32, bool),
        stage: Option<Stage>,
        /// Decoders that failed on this stream.
        excluded: Vec<String>,
        /// A sink description instead of `v4l2sink` (tests).
        test_sink: Option<String>,
    }

    impl Decode {
        /// A decode stage that feeds the device in `slot`, opening `path`
        /// with `format` when the slot is empty.
        pub fn new(
            slot: DeviceSlot,
            path: String,
            format: OutputFormat,
            orientation: Arc<Orientation>,
        ) -> Self {
            Self {
                slot,
                path,
                format,
                applied: orientation.get(),
                orientation,
                stage: None,
                excluded: Vec::new(),
                test_sink: None,
            }
        }

        /// Like [`Decode::new`] with a substitute for `v4l2sink`.
        #[cfg(test)]
        pub(super) fn with_test_sink(
            slot: DeviceSlot,
            sink: &str,
            format: OutputFormat,
            orientation: Arc<Orientation>,
        ) -> Self {
            Self {
                test_sink: Some(sink.to_string()),
                ..Self::new(slot, String::new(), format, orientation)
            }
        }

        /// The open device; opened now if the slot is empty or holds
        /// another node or format.
        fn device(&self) -> Result<Arc<Device>, String> {
            let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(d) = slot.as_ref() {
                if d.path() == self.path && d.format() == self.format {
                    return Ok(d.clone());
                }
            }
            // Close the old one first: a device has one writer.
            *slot = None;
            let d = Arc::new(match &self.test_sink {
                Some(sink) => Device::with_sink(sink, self.format)?,
                None => Device::open(&self.path, self.format)?,
            });
            *slot = Some(d.clone());
            Ok(d)
        }

        fn build(&self, decoder: &str, device: Arc<Device>) -> Result<Stage, String> {
            let (rotation, flip) = self.applied;
            let tune = match decoder {
                // Frame threading adds one frame of delay per thread.
                "avdec_h264" => " max-threads=1 thread-type=slice",
                "nvh264dec" => " max-display-delay=0",
                _ => "",
            };
            let desc = format!(
                "appsrc name=src is-live=true format=time do-timestamp=true \
                 caps=\"video/x-h264,stream-format=byte-stream,alignment=au\" \
                 ! h264parse ! {decoder}{tune} \
                 ! queue max-size-buffers=3 max-size-bytes=0 max-size-time=0 leaky=downstream \
                 ! videoconvert ! videoflip name=flip video-direction={} \
                 ! videoconvert ! videoscale add-borders=true ! videorate \
                 ! capsfilter name=fmt ! appsink name=out sync=false max-buffers=2 drop=true",
                video_direction(rotation, flip)
            );
            let pipeline = gst::parse::launch(&desc)
                .map_err(|e| e.to_string())?
                .downcast::<gst::Pipeline>()
                .map_err(|_| "not a pipeline".to_string())?;
            let src = pipeline
                .by_name("src")
                .and_then(|e| e.downcast::<gst_app::AppSrc>().ok())
                .ok_or_else(|| "no appsrc".to_string())?;
            let out = pipeline
                .by_name("out")
                .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
                .ok_or_else(|| "no appsink".to_string())?;
            // Frames leave this stage exactly as the device takes them.
            pipeline
                .by_name("fmt")
                .ok_or_else(|| "no capsfilter".to_string())?
                .set_property("caps", &device.caps);
            let frames = Arc::new(AtomicU64::new(0));
            let counter = frames.clone();
            out.set_callbacks(
                gst_app::AppSinkCallbacks::builder()
                    .new_sample(move |sink| {
                        let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                        if let Some(buffer) = sample.buffer() {
                            // A shallow copy: the output stage stamps it itself.
                            device.push_frame(buffer.copy());
                            counter.fetch_add(1, Ordering::SeqCst);
                        }
                        Ok(gst::FlowSuccess::Ok)
                    })
                    .build(),
            );
            let bus = pipeline.bus().ok_or_else(|| "no bus".to_string())?;
            if pipeline.set_state(gst::State::Playing).is_err() {
                let detail =
                    bus_error(&bus).unwrap_or_else(|| "the pipeline did not start".to_string());
                let _ = pipeline.set_state(gst::State::Null);
                return Err(detail);
            }
            Ok(Stage {
                flip: pipeline.by_name("flip"),
                pipeline,
                src,
                bus,
                decoder: decoder.to_string(),
                frames,
            })
        }

        /// Build a stage on the first decoder that starts.
        fn build_first(&mut self) -> Result<(), String> {
            self.stage = None;
            if !has_factory("h264parse") {
                let package =
                    tether_distro::family().what_to_install(tether_distro::Component::GstBad);
                // Translators: {package} is the name of a package, or a description of what to install.
                return Err(gettext_f(
                    "The video parser is not installed (install {package})",
                    &[("package", &package)],
                ));
            }
            let device = self.device()?;
            self.applied = self.orientation.get();
            let preferred = std::env::var(DECODER_ENV).ok();
            let package =
                tether_distro::family().what_to_install(tether_distro::Component::H264Decoder);
            // Translators: {package} is the name of a package, or a description of what to install.
            let mut last = gettext_f(
                "No H.264 video decoder is installed (install {package})",
                &[("package", &package)],
            );
            for name in decoder_order(preferred.as_deref()) {
                if self.excluded.contains(&name) || !has_factory(&name) {
                    continue;
                }
                match self.build(&name, device.clone()) {
                    Ok(stage) => {
                        info!("webcam decoder: {name}");
                        self.stage = Some(stage);
                        return Ok(());
                    }
                    Err(e) => {
                        debug!("webcam: decoder {name} did not start: {e}");
                        last = format!("{name}: {e}");
                    }
                }
            }
            Err(last)
        }

        #[cfg(test)]
        pub(super) fn frames(&self) -> u64 {
            self.stage
                .as_ref()
                .map(|s| s.frames.load(Ordering::SeqCst))
                .unwrap_or(0)
        }
    }

    impl Sink for Decode {
        fn start(&mut self, meta: &pb::CameraMeta) -> Result<String, String> {
            match pb::VideoCodec::try_from(meta.codec) {
                Ok(pb::VideoCodec::H264) | Ok(pb::VideoCodec::Unspecified) => {}
                other => return Err(format!("unsupported camera codec {other:?}")),
            }
            self.excluded.clear();
            self.build_first()?;
            Ok(self
                .stage
                .as_ref()
                .map(|s| s.decoder.clone())
                .unwrap_or_default())
        }

        fn push(&mut self, unit: Vec<u8>, _key: bool) -> Result<Pushed, String> {
            // The device went away (module unloaded, consumer trouble).
            let device_error = {
                let slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
                slot.as_ref().and_then(|d| d.error())
            };
            if let Some(e) = device_error {
                super::release(&self.slot);
                return Err(gettext_f(
                    "The virtual camera failed: {error}",
                    &[("error", &e)],
                ));
            }
            let Some(stage) = self.stage.as_ref() else {
                return Err("camera stream without a pipeline".into());
            };
            if let Some(e) = bus_error(&stage.bus) {
                if stage.frames.load(Ordering::SeqCst) > 0 {
                    return Err(gettext_f(
                        "The video decoder failed: {error}",
                        &[("error", &e)],
                    ));
                }
                // It never produced a frame: try the next decoder.
                warn!(
                    "webcam: decoder {} failed ({e}); trying another",
                    stage.decoder
                );
                let failed = stage.decoder.clone();
                self.excluded.push(failed);
                self.build_first()?;
                return Ok(Pushed::NeedKeyframe);
            }
            let want = self.orientation.get();
            if want != self.applied {
                self.applied = want;
                if let Some(flip) = &stage.flip {
                    flip.set_property_from_str("video-direction", video_direction(want.0, want.1));
                }
            }
            stage
                .src
                .push_buffer(gst::Buffer::from_mut_slice(unit))
                .map(|_| Pushed::Ok)
                .map_err(|e| format!("camera pipeline: {e:?}"))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::webcam::{release, Assembler, FLAG_KEY};

        /// Encode a test pattern as H.264 access units (parameter sets in
        /// band); `None` when no encoder is installed.
        fn h264_units(pattern: &str, w: u32, h: u32, count: usize) -> Option<Vec<(Vec<u8>, bool)>> {
            gst::init().ok()?;
            let encoder = if has_factory("x264enc") {
                "x264enc tune=zerolatency speed-preset=ultrafast key-int-max=15"
            } else if has_factory("openh264enc") {
                "openh264enc gop-size=15"
            } else {
                eprintln!("skipping: no H.264 encoder element is installed");
                return None;
            };
            for element in [
                "videotestsrc",
                "h264parse",
                "videoflip",
                "videoscale",
                "videorate",
            ] {
                if !has_factory(element) {
                    eprintln!("skipping: GStreamer element {element} is not installed");
                    return None;
                }
            }
            let pipeline = gst::parse::launch(&format!(
                "videotestsrc num-buffers={count} pattern={pattern} \
                 ! video/x-raw,format=I420,width={w},height={h},framerate=30/1 \
                 ! {encoder} ! h264parse config-interval=-1 \
                 ! video/x-h264,stream-format=byte-stream,alignment=au \
                 ! appsink name=out sync=false"
            ))
            .ok()?
            .downcast::<gst::Pipeline>()
            .ok()?;
            let sink = pipeline
                .by_name("out")?
                .downcast::<gst_app::AppSink>()
                .ok()?;
            pipeline.set_state(gst::State::Playing).ok()?;
            let mut units = Vec::new();
            while let Ok(sample) = sink.pull_sample() {
                let buffer = sample.buffer()?;
                let key = !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT);
                units.push((buffer.map_readable().ok()?.to_vec(), key));
            }
            let _ = pipeline.set_state(gst::State::Null);
            Some(units)
        }

        fn software_decoder() -> Option<&'static str> {
            super::super::SOFTWARE_DECODERS
                .into_iter()
                .find(|d| has_factory(d))
        }

        /// Pixels looked at in every frame that reaches the device.
        const PROBES: [(usize, usize); 8] = [
            (640, 360),
            (10, 360),
            (1270, 360),
            (200, 20),
            (1100, 700),
            (200, 360),
            (400, 20),
            (1000, 360),
        ];
        const CENTRE: usize = 0;
        const LEFT: usize = 1;
        const RIGHT: usize = 2;
        const TOP_AT_200: usize = 3;
        const BOTTOM_AT_1100: usize = 4;
        const MIDDLE_AT_200: usize = 5;
        const TOP_AT_400: usize = 6;
        const MIDDLE_AT_1000: usize = 7;

        /// Caps, size and the luma at [`PROBES`] of one frame.
        type Frame = (String, usize, [u8; 8]);
        type Frames = Arc<Mutex<Vec<Frame>>>;

        /// A device whose "V4L2 sink" records every frame it is given.
        fn recording_device(slot: &DeviceSlot) -> Frames {
            let frames: Frames = Arc::default();
            let device = slot.lock().unwrap().clone().expect("device is open");
            let sink = device
                .pipeline()
                .by_name("sink")
                .unwrap()
                .downcast::<gst_app::AppSink>()
                .unwrap();
            let rec = frames.clone();
            sink.set_callbacks(
                gst_app::AppSinkCallbacks::builder()
                    .new_sample(move |sink| {
                        let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                        let caps = sample.caps().map(|c| c.to_string()).unwrap_or_default();
                        let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                        let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
                        let mut luma = [0u8; 8];
                        if map.len() == 1280 * 720 * 2 {
                            for (i, (x, y)) in PROBES.iter().enumerate() {
                                // YUY2: two bytes per pixel, luma first.
                                luma[i] = map[(y * 1280 + x) * 2];
                            }
                        }
                        rec.lock().unwrap().push((caps, map.len(), luma));
                        Ok(gst::FlowSuccess::Ok)
                    })
                    .build(),
            );
            frames
        }

        fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !done() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn meta(w: u32, h: u32) -> pb::CameraMeta {
            pb::CameraMeta {
                codec: pb::VideoCodec::H264 as i32,
                width: w,
                height: h,
                fps: 30,
                device_camera: "0".into(),
                facing: pb::CameraFacing::Back as i32,
                sensor_orientation: 90,
            }
        }

        const TEST_SINK: &str = "appsink name=sink sync=false max-buffers=4 drop=true";
        const WHITE: u8 = 200;
        const BLACK: u8 = 32;

        fn feed(decode: &mut Decode, units: &[(Vec<u8>, bool)]) {
            let mut asm = Assembler::default();
            for (unit, key) in units {
                if let Some((unit, key)) = asm.push(if *key { FLAG_KEY } else { 0 }, unit) {
                    assert_eq!(decode.push(unit, key), Ok(Pushed::Ok));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }

        #[test]
        fn decodes_rotates_and_letterboxes_into_a_fixed_format() {
            let Some(white) = h264_units("white", 640, 480, 60) else {
                return;
            };
            let Some(wide) = h264_units("white", 1280, 720, 30) else {
                return;
            };
            let Some(decoder) = software_decoder() else {
                eprintln!("skipping: no software H.264 decoder is installed");
                return;
            };
            // One decoder for the whole test, whatever the machine has.
            std::env::set_var(DECODER_ENV, decoder);
            let format = OutputFormat::default();
            let slot: DeviceSlot = Arc::default();
            let orientation = Arc::new(Orientation::new(0, false));
            let mut decode =
                Decode::with_test_sink(slot.clone(), TEST_SINK, format, orientation.clone());
            assert_eq!(decode.start(&meta(640, 480)).unwrap(), decoder);
            let frames = recording_device(&slot);
            let device = slot.lock().unwrap().clone().unwrap();
            // The first frame at the device that shows this.
            let find = |what: &str, shows: &dyn Fn(&[u8; 8]) -> bool| -> [u8; 8] {
                let mut found = None;
                wait_for(what, || {
                    found = frames
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|(_, _, luma)| shows(luma))
                        .map(|(_, _, luma)| *luma);
                    found.is_some()
                });
                found.unwrap()
            };

            // Before any picture: black standby frames in the device format.
            wait_for("standby frames", || frames.lock().unwrap().len() >= 2);
            {
                let f = frames.lock().unwrap();
                let (caps, len, luma) = &f[0];
                assert!(caps.contains("format=(string)YUY2"), "{caps}");
                assert!(caps.contains("width=(int)1280") && caps.contains("height=(int)720"));
                assert!(caps.contains("framerate=(fraction)30/1"), "{caps}");
                assert_eq!(*len, 1280 * 720 * 2);
                assert!(luma.iter().all(|l| *l < BLACK), "{luma:?}");
            }

            // 4:3 into 16:9: 640x480 becomes 960x720, the picture spans
            // x = 160..1120 with black bars left and right.
            feed(&mut decode, &white[..30]);
            wait_for("decoded frames", || decode.frames() >= 2);
            let luma = find("a white frame at the device", &|l| l[CENTRE] > WHITE);
            assert!(luma[LEFT] < BLACK && luma[RIGHT] < BLACK, "{luma:?}");
            assert!(luma[TOP_AT_200] > WHITE && luma[BOTTOM_AT_1100] > WHITE);
            assert!(luma[MIDDLE_AT_200] > WHITE && luma[MIDDLE_AT_1000] > WHITE);

            // Turned by 90 degrees it is 540 wide: x = 370..910.
            orientation.set(90, true);
            feed(&mut decode, &white[30..]);
            let luma = find("a rotated frame at the device", &|l| {
                l[CENTRE] > WHITE && l[MIDDLE_AT_200] < BLACK
            });
            assert!(luma[TOP_AT_400] > WHITE && luma[MIDDLE_AT_1000] < BLACK);
            assert!(luma[LEFT] < BLACK && luma[RIGHT] < BLACK, "{luma:?}");
            assert!(device.error().is_none());

            // A second capture with another size (a camera switch): a new
            // decode stage, the same device, the same format.
            drop(decode);
            let mut decode2 = Decode::with_test_sink(
                slot.clone(),
                TEST_SINK,
                format,
                Arc::new(Orientation::new(0, false)),
            );
            decode2.start(&meta(1280, 720)).unwrap();
            assert!(
                Arc::ptr_eq(&device, &slot.lock().unwrap().clone().unwrap()),
                "the device stays open across captures"
            );
            feed(&mut decode2, &wide);
            find("a full-width frame at the device", &|l| {
                l[LEFT] > WHITE && l[RIGHT] > WHITE
            });
            {
                let f = frames.lock().unwrap();
                let first_caps = &f[0].0;
                assert!(
                    f.iter()
                        .all(|(caps, len, _)| caps == first_caps && *len == 1280 * 720 * 2),
                    "the device format never changes"
                );
            }
            drop(decode2);
            release(&slot);
            std::env::remove_var(DECODER_ENV);
        }

        /// The real thing, on request: `TETHER_TEST_WEBCAM_DEVICE=/dev/video42
        /// cargo test -p tetherd feeds_a_real_loopback_device -- --nocapture`.
        /// Feeds a v4l2loopback device through `v4l2sink` and reads it back
        /// with `v4l2src`. Only ever touches a virtual device.
        #[test]
        fn feeds_a_real_loopback_device() {
            let Ok(path) = std::env::var("TETHER_TEST_WEBCAM_DEVICE") else {
                return;
            };
            let nr: u32 = path
                .strip_prefix("/dev/video")
                .and_then(|n| n.parse().ok())
                .expect("a /dev/videoN path");
            assert!(
                crate::webcam_setup::Probe::default()
                    .virtual_devices()
                    .iter()
                    .any(|(n, _)| *n == nr),
                "{path} is not a virtual video device; refusing to touch it"
            );
            let Some(first) = h264_units("smpte", 640, 480, 90) else {
                return;
            };
            let Some(second) = h264_units("ball", 1280, 720, 90) else {
                return;
            };
            let format = OutputFormat::default();
            let slot: DeviceSlot = Arc::default();
            let orientation = Arc::new(Orientation::new(0, false));
            let mut decode = Decode::new(slot.clone(), path.clone(), format, orientation.clone());
            let decoder = decode
                .start(&meta(640, 480))
                .expect("v4l2sink opens the device");
            let device = slot.lock().unwrap().clone().unwrap();
            assert_eq!(device.path(), path);

            // A consumer, as a call app would be one.
            let reader = gst::parse::launch(&format!(
                "v4l2src device={path} ! appsink name=r sync=false max-buffers=4 drop=true"
            ))
            .unwrap()
            .downcast::<gst::Pipeline>()
            .unwrap();
            let seen: Arc<Mutex<Vec<(String, usize)>>> = Arc::default();
            let rec = seen.clone();
            reader
                .by_name("r")
                .unwrap()
                .downcast::<gst_app::AppSink>()
                .unwrap()
                .set_callbacks(
                    gst_app::AppSinkCallbacks::builder()
                        .new_sample(move |sink| {
                            let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                            let caps = sample.caps().map(|c| c.to_string()).unwrap_or_default();
                            let size = sample.buffer().map(|b| b.size()).unwrap_or(0);
                            rec.lock().unwrap().push((caps, size));
                            Ok(gst::FlowSuccess::Ok)
                        })
                        .build(),
                );
            let reader_bus = reader.bus().unwrap();
            // With exclusive_caps the node turns into a capture device when
            // the first frame has been written (the standby frames do that).
            wait_for("the device to become a capture device", || {
                if reader.set_state(gst::State::Playing).is_ok() {
                    return true;
                }
                let _ = reader.set_state(gst::State::Null);
                while reader_bus.pop().is_some() {}
                false
            });
            let count = || seen.lock().unwrap().len();
            let healthy = |what: &str| {
                if let Some(e) = bus_error(&reader_bus) {
                    panic!("the consumer failed {what}: {e}");
                }
                if let Some(e) = device.error() {
                    panic!("the device failed {what}: {e}");
                }
            };

            // Standby frames reach the consumer before any picture.
            wait_for("standby frames at the consumer", || count() >= 10);
            healthy("on standby");
            let standby = count();

            // First capture, real time, with a rotation half-way.
            let feed_paced = |decode: &mut Decode, units: &[(Vec<u8>, bool)]| {
                let mut asm = Assembler::default();
                for (i, (unit, key)) in units.iter().enumerate() {
                    if i == units.len() / 2 {
                        orientation.set(90, false);
                    }
                    if let Some((unit, key)) = asm.push(if *key { FLAG_KEY } else { 0 }, unit) {
                        assert_eq!(decode.push(unit, key), Ok(Pushed::Ok));
                    }
                    std::thread::sleep(Duration::from_millis(33));
                }
            };
            feed_paced(&mut decode, &first);
            let decoded_first = decode.frames();
            healthy("during the first capture");
            let after_first = count();

            // A camera switch: the capture ends, a second passes on standby,
            // another one starts with a different size.
            drop(decode);
            std::thread::sleep(Duration::from_secs(1));
            healthy("between captures");
            let after_gap = count();
            let mut decode2 = Decode::new(slot.clone(), path.clone(), format, orientation.clone());
            decode2.start(&meta(1280, 720)).unwrap();
            assert!(
                Arc::ptr_eq(&device, &slot.lock().unwrap().clone().unwrap()),
                "the device stays open across captures"
            );
            feed_paced(&mut decode2, &second);
            let decoded_second = decode2.frames();
            healthy("during the second capture");
            let total = count();

            let seen = seen.lock().unwrap();
            let caps = seen[0].0.clone();
            eprintln!(
                "decoder {decoder}; consumer caps: {caps}\n\
                 consumer frames: {standby} on standby, {} during capture 1 \
                 ({decoded_first} decoded), {} in the gap, {} during capture 2 \
                 ({decoded_second} decoded), {total} in total",
                after_first - standby,
                after_gap - after_first,
                total - after_gap
            );
            assert!(caps.contains("YUY2"), "{caps}");
            assert!(caps.contains("width=(int)1280") && caps.contains("height=(int)720"));
            assert!(
                seen.iter()
                    .all(|(c, size)| *c == caps && *size == 1280 * 720 * 2),
                "the consumer never saw another format"
            );
            // Three seconds of 30 fps each; allow for start-up and scheduling.
            assert!(
                after_first - standby >= 60,
                "capture 1 reached the consumer"
            );
            assert!(after_gap - after_first >= 15, "standby frames in the gap");
            assert!(total - after_gap >= 60, "capture 2 reached the consumer");
            assert!(decoded_first >= 60 && decoded_second >= 60);
            drop(seen);
            let _ = reader.set_state(gst::State::Null);
            drop(decode2);
            drop(device);
            release(&slot);
        }

        #[test]
        fn rotation_and_flip_map_to_the_right_video_direction() {
            if gst::init().is_err() || !has_factory("videoflip") {
                return;
            }
            // 4 x 2 grey image, rows "0 1 2 3" and "4 5 6 7".
            let turn = |rotation: u32, flip: bool| -> Vec<Vec<u8>> {
                let pipeline = gst::parse::launch(&format!(
                    "appsrc name=src caps=\"video/x-raw,format=GRAY8,width=4,height=2,framerate=1/1\" \
                     format=time ! videoflip video-direction={} ! appsink name=out sync=false",
                    video_direction(rotation, flip)
                ))
                .unwrap()
                .downcast::<gst::Pipeline>()
                .unwrap();
                let src = pipeline
                    .by_name("src")
                    .unwrap()
                    .downcast::<gst_app::AppSrc>()
                    .unwrap();
                let out = pipeline
                    .by_name("out")
                    .unwrap()
                    .downcast::<gst_app::AppSink>()
                    .unwrap();
                pipeline.set_state(gst::State::Playing).unwrap();
                src.push_buffer(gst::Buffer::from_slice([0u8, 1, 2, 3, 4, 5, 6, 7]))
                    .unwrap();
                src.end_of_stream().unwrap();
                let sample = out.pull_sample().unwrap();
                let s = sample.caps().unwrap().structure(0).unwrap().to_owned();
                let (w, h) = (
                    s.get::<i32>("width").unwrap() as usize,
                    s.get::<i32>("height").unwrap() as usize,
                );
                let map = sample.buffer().unwrap().map_readable().unwrap();
                // GRAY8 rows are padded to a multiple of four bytes.
                let stride = w.div_ceil(4) * 4;
                let rows = (0..h)
                    .map(|y| map[y * stride..y * stride + w].to_vec())
                    .collect();
                let _ = pipeline.set_state(gst::State::Null);
                rows
            };
            assert_eq!(turn(0, false), [[0, 1, 2, 3], [4, 5, 6, 7]]);
            assert_eq!(turn(0, true), [[3, 2, 1, 0], [7, 6, 5, 4]]);
            assert_eq!(turn(180, false), [[7, 6, 5, 4], [3, 2, 1, 0]]);
            assert_eq!(turn(180, true), [[4, 5, 6, 7], [0, 1, 2, 3]]);
            // Clockwise: the left column becomes the top row, read upwards.
            assert_eq!(turn(90, false), [[4, 0], [5, 1], [6, 2], [7, 3]]);
            assert_eq!(turn(270, false), [[3, 7], [2, 6], [1, 5], [0, 4]]);
            // Rotated, then mirrored left to right.
            assert_eq!(turn(90, true), [[0, 4], [1, 5], [2, 6], [3, 7]]);
            assert_eq!(turn(270, true), [[7, 3], [6, 2], [5, 1], [4, 0]]);
        }

        #[test]
        fn a_missing_device_is_an_error() {
            if super::sink_available().is_err() {
                return;
            }
            let e = Device::open("/dev/video-tether-does-not-exist", OutputFormat::default())
                .err()
                .expect("no such device");
            assert!(e.contains("/dev/video-tether-does-not-exist"), "{e}");
            // The decode stage reports it instead of starting.
            let slot: DeviceSlot = Arc::default();
            let mut decode = Decode::new(
                slot.clone(),
                "/dev/video-tether-does-not-exist".into(),
                OutputFormat::default(),
                Arc::new(Orientation::default()),
            );
            if has_factory("h264parse") {
                assert!(decode.start(&meta(640, 480)).is_err());
            }
            assert!(slot.lock().unwrap().is_none());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(width: u32, height: u32) -> pb::CameraSize {
        pb::CameraSize { width, height }
    }

    #[test]
    fn output_format_from_config() {
        assert_eq!(parse_size("1280x720"), Some((1280, 720)));
        assert_eq!(parse_size(" 640 x 480 "), Some((640, 480)));
        assert_eq!(parse_size("1920X1080"), Some((1920, 1080)));
        assert_eq!(parse_size("800x600"), None);
        assert_eq!(parse_size("big"), None);
        assert_eq!(output_format("", 0), OutputFormat::default());
        assert_eq!(
            output_format("1920x1080", 60),
            OutputFormat {
                width: 1920,
                height: 1080,
                fps: 60
            }
        );
        assert_eq!(output_format("4096x2160", 500), OutputFormat::default());
        assert_eq!(output_format("640x480", 15).fps, 15);
    }

    #[test]
    fn capture_size_choice() {
        let listed = [
            size(4000, 3000),
            size(1920, 1080),
            size(1440, 1080),
            size(1280, 720),
            size(960, 720),
            size(640, 480),
            size(320, 240),
        ];
        // An exact match.
        assert_eq!(choose_size(&listed, 1280, 720), Some((1280, 720)));
        assert_eq!(choose_size(&listed, 1920, 1080), Some((1920, 1080)));
        assert_eq!(choose_size(&listed, 640, 480), Some((640, 480)));
        // Same aspect ratio, not larger than the output.
        let no_720 = [size(1920, 1080), size(960, 720), size(640, 360)];
        assert_eq!(choose_size(&no_720, 1280, 720), Some((640, 360)));
        // No size of that shape: the largest that fits.
        let four_three = [size(4000, 3000), size(960, 720), size(640, 480)];
        assert_eq!(choose_size(&four_three, 1280, 720), Some((960, 720)));
        // Everything is larger: the smallest of the right shape, else the smallest.
        let large = [size(3840, 2160), size(1920, 1080), size(1600, 1200)];
        assert_eq!(choose_size(&large, 1280, 720), Some((1920, 1080)));
        assert_eq!(
            choose_size(&[size(4000, 3000), size(1600, 1200)], 1280, 720),
            Some((1600, 1200))
        );
        // Nothing listed: the helper decides.
        assert_eq!(choose_size(&[], 1280, 720), None);
        assert_eq!(choose_size(&[size(0, 0)], 1280, 720), None);
    }

    #[test]
    fn frame_rate_and_camera_choice() {
        assert_eq!(choose_fps(&[15, 24, 30, 60], 30), 30);
        assert_eq!(choose_fps(&[15, 24, 60], 30), 24);
        assert_eq!(choose_fps(&[20, 40], 30), 20);
        assert_eq!(choose_fps(&[], 30), 30);
        let cameras = [
            pb::CameraInfo {
                id: "0".into(),
                facing: pb::CameraFacing::Back as i32,
                ..Default::default()
            },
            pb::CameraInfo {
                id: "1".into(),
                facing: pb::CameraFacing::Front as i32,
                ..Default::default()
            },
            pb::CameraInfo {
                id: "2".into(),
                facing: pb::CameraFacing::Back as i32,
                ..Default::default()
            },
        ];
        assert_eq!(pick_camera(&cameras, "back").unwrap().id, "0");
        assert_eq!(pick_camera(&cameras, "front").unwrap().id, "1");
        assert_eq!(pick_camera(&cameras, "2").unwrap().id, "2");
        assert!(pick_camera(&cameras, "7").is_none());
        assert!(pick_camera(&[], "back").is_none());
        assert_eq!(facing_name(pb::CameraFacing::External as i32), "external");
        assert_eq!(facing_name(0), "");
    }

    #[test]
    fn orientation_and_decoder_order() {
        let o = Orientation::new(270, true);
        assert_eq!(o.get(), (270, true));
        o.set(90, false);
        assert_eq!(o.get(), (90, false));
        assert_eq!(Orientation::default().get(), (0, false));
        assert_eq!(video_direction(0, false), "identity");
        assert_eq!(video_direction(90, false), "90r");
        assert_eq!(video_direction(270, false), "90l");
        assert_eq!(video_direction(0, true), "horiz");
        assert_eq!(video_direction(45, false), "identity");
        assert_eq!(
            decoder_order(None),
            [
                "vah264dec",
                "nvh264dec",
                "v4l2slh264dec",
                "avdec_h264",
                "openh264dec"
            ]
        );
        assert_eq!(decoder_order(Some("openh264dec"))[0], "openh264dec");
        assert_eq!(decoder_order(Some("openh264dec")).len(), 5);
        assert_eq!(decoder_order(Some(" ")).len(), 5);
    }

    #[test]
    fn assembler_merges_config_and_waits_for_a_key_frame() {
        let mut a = Assembler::default();
        assert_eq!(a.push(0, b"p-frame"), None, "nothing before a key frame");
        assert_eq!(a.push(FLAG_CONFIG, b"sps+pps"), None);
        assert_eq!(
            a.push(FLAG_KEY, b"idr"),
            Some((b"sps+ppsidr".to_vec(), true))
        );
        assert_eq!(a.push(0, b"p"), Some((b"p".to_vec(), false)));
        assert_eq!(a.push(0, b""), None);
        a.restart();
        assert_eq!(a.push(0, b"p"), None);
        assert_eq!(
            a.push(FLAG_KEY, b"idr2"),
            Some((b"sps+ppsidr2".to_vec(), true))
        );
    }

    #[derive(Default)]
    struct Seen {
        starts: Vec<(u32, u32)>,
        units: Vec<(Vec<u8>, bool)>,
    }
    struct Count(Arc<Mutex<Seen>>);
    impl Sink for Count {
        fn start(&mut self, meta: &pb::CameraMeta) -> Result<String, String> {
            if meta.width == 13 {
                return Err("no decoder".into());
            }
            self.0
                .lock()
                .unwrap()
                .starts
                .push((meta.width, meta.height));
            Ok("fakedec".into())
        }
        fn push(&mut self, unit: Vec<u8>, key: bool) -> Result<Pushed, String> {
            if unit.ends_with(b"boom") {
                return Err("device went away".into());
            }
            if unit.ends_with(b"swap") {
                return Ok(Pushed::NeedKeyframe);
            }
            self.0.lock().unwrap().units.push((unit, key));
            Ok(Pushed::Ok)
        }
    }

    pub(crate) fn record(kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![kind];
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    pub(crate) fn packet(pts: u64, flags: u8, data: &[u8]) -> Vec<u8> {
        let mut p = pts.to_be_bytes().to_vec();
        p.push(flags);
        p.extend_from_slice(data);
        record(KIND_VIDEO, &p)
    }

    pub(crate) fn meta(width: u32, height: u32) -> Vec<u8> {
        record(
            KIND_META,
            &pb::CameraMeta {
                codec: pb::VideoCodec::H264 as i32,
                width,
                height,
                fps: 30,
                device_camera: "1".into(),
                facing: pb::CameraFacing::Front as i32,
                sensor_orientation: 270,
            }
            .encode_to_vec(),
        )
    }

    #[tokio::test]
    async fn reads_meta_and_packets_until_the_stream_ends() {
        let mut wire = meta(1280, 720);
        wire.extend(packet(0, FLAG_CONFIG, b"cfg"));
        wire.extend(packet(0, 0, b"late p-frame"));
        wire.extend(packet(0, FLAG_KEY, b"idr"));
        wire.extend(record(9, b"future record kind"));
        wire.extend(packet(33_000, 0, b"p1"));
        wire.extend(packet(66_000, 0, b"swap"));
        wire.extend(packet(99_000, 0, b"dropped until the next key frame"));
        wire.extend(packet(132_000, FLAG_KEY, b"idr2"));
        let seen = Arc::new(Mutex::new(Seen::default()));
        let mut streaming = Vec::new();
        let mut keyframes = 0;
        let r = run(wire.as_slice(), Count(seen.clone()), |ev| match ev {
            Event::Streaming { meta, decoder } => {
                streaming.push((meta.width, meta.device_camera.clone(), decoder.to_string()))
            }
            Event::NeedKeyframe => keyframes += 1,
        })
        .await;
        assert_eq!(r, Ok(()));
        assert_eq!(
            streaming,
            vec![(1280, "1".to_string(), "fakedec".to_string())]
        );
        assert_eq!(keyframes, 1);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.starts, vec![(1280, 720)]);
        assert_eq!(
            seen.units,
            vec![
                (b"cfgidr".to_vec(), true),
                (b"p1".to_vec(), false),
                (b"cfgidr2".to_vec(), true)
            ]
        );
    }

    #[tokio::test]
    async fn errors_are_reported() {
        let count = || Count(Arc::default());
        // No meta first.
        let wire = packet(0, FLAG_KEY, b"x");
        assert!(run(wire.as_slice(), count(), |_| {}).await.is_err());
        // The pipeline cannot be built.
        let wire = meta(13, 13);
        assert_eq!(
            run(wire.as_slice(), count(), |_| panic!("not streaming")).await,
            Err("no decoder".into())
        );
        // The sink fails later.
        let mut wire = meta(640, 480);
        wire.extend(packet(0, FLAG_KEY, b"boom"));
        assert_eq!(
            run(wire.as_slice(), count(), |_| {}).await,
            Err("device went away".into())
        );
        // A stream cut mid-record is an end of stream.
        let mut wire = meta(640, 480);
        wire.extend(&[KIND_VIDEO, 0, 0, 0, 30, 1]);
        assert_eq!(run(wire.as_slice(), count(), |_| {}).await, Ok(()));
        // Garbage.
        let mut wire = meta(640, 480);
        wire.extend(record(KIND_VIDEO, b"short"));
        assert!(run(wire.as_slice(), count(), |_| {}).await.is_err());
        let wire = record(KIND_META, &[0xff, 0xff, 0xff]);
        assert!(run(wire.as_slice(), count(), |_| {}).await.is_err());
        let mut big = &[KIND_VIDEO, 0x7f, 0, 0, 0][..];
        assert!(read_record(&mut big).await.is_err());
        assert!(split_packet(&[0; 8]).is_none());
    }

    #[test]
    fn releasing_an_empty_slot_is_fine() {
        let slot: DeviceSlot = Arc::default();
        release(&slot);
        assert!(slot.lock().unwrap().is_none());
    }
}
