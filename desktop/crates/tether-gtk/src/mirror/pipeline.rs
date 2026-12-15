// SPDX-License-Identifier: GPL-3.0-or-later
//! The decode pipeline of the mirror window (ADR-0018, cargo feature
//! `mirror`): `appsrc ! h264parse ! <decoder> ! queue ! glsinkbin
//! (gtk4paintablesink)`, live, unsynchronised, late frames dropped.
//!
//! `gtk4paintablesink` is linked statically (`gst-plugin-gtk4`), because
//! Ubuntu 24.04 and Mint 22 do not package it. The decoder is picked at run
//! time: hardware first (`vah264dec`, `nvh264dec`, `v4l2slh264dec`), then
//! software (`avdec_h264`, `openh264dec`); `TETHER_VIDEO_DECODER` or the
//! "software decoding" preference override the order.
//!
//! Threads: the pipeline is built and torn down on the GTK main thread (the
//! paintable lives there). The connection's reader thread pushes buffers
//! through a [`FeederSlot`], which the main thread refills whenever it builds
//! a new pipeline (new stream size, decoder fallback).

use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use gst::prelude::*;
use gtk::gdk;
use tether_proto::v1::MirrorMeta;
use tracing::{debug, info, warn};

use super::framing::{AccessUnitAssembler, VideoPacket};
use crate::i18n::{gettext, gettext_f};

/// Hardware decoders, in order of preference.
pub const HARDWARE_DECODERS: [&str; 3] = ["vah264dec", "nvh264dec", "v4l2slh264dec"];
/// Software decoders, in order of preference.
pub const SOFTWARE_DECODERS: [&str; 2] = ["avdec_h264", "openh264dec"];
/// Environment override: a decoder element name tried before all others.
pub const DECODER_ENV: &str = "TETHER_VIDEO_DECODER";

/// Initialise GStreamer and register the static GTK4 sink, once.
pub fn init() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        gst::init()
            .map_err(|e| gettext_f("GStreamer could not start: {error}", &[("error", &e)]))?;
        gstgtk4::plugin_register_static()
            // Translators: follows "The video cannot be shown: " or stands alone
            // in a banner.
            .map_err(|e| {
                gettext_f(
                    "the built-in video sink could not be registered: {error}",
                    &[("error", &e)],
                )
            })?;
        Ok(())
    })
    .clone()
}

/// The order decoders are tried in. `preferred` (the environment override)
/// goes first; `software_only` leaves the hardware ones out.
pub fn decoder_order(preferred: Option<&str>, software_only: bool) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    if let Some(p) = preferred.map(str::trim).filter(|p| !p.is_empty()) {
        order.push(p.to_owned());
    }
    let hardware: &[&str] = if software_only {
        &[]
    } else {
        &HARDWARE_DECODERS
    };
    for name in hardware.iter().chain(SOFTWARE_DECODERS.iter()) {
        if !order.iter().any(|o| o == name) {
            order.push((*name).to_owned());
        }
    }
    order
}

fn has_factory(name: &str) -> bool {
    gst::ElementFactory::find(name).is_some()
}

/// Decoders from [`decoder_order`] that are installed on this system.
pub fn available_decoders(software_only: bool) -> Vec<String> {
    let preferred = std::env::var(DECODER_ENV).ok();
    decoder_order(preferred.as_deref(), software_only)
        .into_iter()
        .filter(|name| has_factory(name))
        .collect()
}

/// A precise message when a required plugin is not installed, instead of a
/// pipeline error later.
pub fn missing_plugins() -> Option<String> {
    missing_plugins_message(
        tether_distro::family(),
        has_factory("h264parse"),
        !available_decoders(false).is_empty(),
        has_factory("appsrc"),
    )
}

/// The wording of [`missing_plugins`], with this distribution's package
/// names.
fn missing_plugins_message(
    family: tether_distro::Family,
    parser: bool,
    decoder: bool,
    appsrc: bool,
) -> Option<String> {
    use tether_distro::Component;
    let (what, component) = if !parser {
        (
            gettext("The video parser is not installed."),
            Component::GstBad,
        )
    } else if !decoder {
        // The hardware decoders come with the parser's package; what is
        // left to install is a software decoder.
        (
            gettext("No H.264 video decoder is installed."),
            Component::H264Decoder,
        )
    } else if !appsrc {
        (
            gettext("A basic video component is not installed."),
            Component::GstBase,
        )
    } else {
        return None;
    };
    let install = family.install_sentence(component);
    // Two whole sentences, each translated on its own.
    Some(format!("{what} {install}"))
}

/// Sizes of the frames that came out of the decoder (tests only).
#[cfg(test)]
#[derive(Debug, Clone, Default)]
pub struct FrameProbe(pub Arc<Mutex<Vec<(u32, u32)>>>);

/// Where decoded frames go.
pub enum SinkKind {
    /// `gtk4paintablesink` (inside `glsinkbin` when GTK has a GL context).
    Gtk,
    /// An `appsink` that records the size of every decoded frame.
    #[cfg(test)]
    Probe(FrameProbe),
}

/// One built pipeline. Dropping it stops it.
pub struct Pipeline {
    pipeline: gst::Pipeline,
    appsrc: gst_app::AppSrc,
    decoder: String,
    paintable: Option<gdk::Paintable>,
}

fn make(factory: &str) -> Result<gst::Element, String> {
    gst::ElementFactory::make(factory)
        .build()
        // Translators: follows "The video cannot be shown: "; {name} is the
        // technical name of a GStreamer element.
        .map_err(|_| {
            gettext_f(
                "the video component “{name}” is not installed",
                &[("name", &factory)],
            )
        })
}

fn set_if_present(element: &gst::Element, name: &str, value: &str) {
    if element.find_property(name).is_some() {
        element.set_property_from_str(name, value);
    }
}

impl Pipeline {
    /// Build `appsrc ! h264parse ! <decoder> ! … ! sink` and bring it to
    /// PLAYING. Fails when an element is missing or refuses to start, so the
    /// caller can try the next decoder.
    pub fn build(decoder: &str, sink: SinkKind) -> Result<Self, String> {
        init()?;
        let pipeline = gst::Pipeline::new();

        let caps = gst::Caps::builder("video/x-h264")
            .field("stream-format", "byte-stream")
            .field("alignment", "au")
            .build();
        let appsrc = gst_app::AppSrc::builder()
            .caps(&caps)
            .is_live(true)
            .format(gst::Format::Time)
            .stream_type(gst_app::AppStreamType::Stream)
            .do_timestamp(true)
            .block(false)
            .build();
        // Never let appsrc drop encoded frames: a lost P-frame corrupts the
        // picture until the next key frame.
        set_if_present(appsrc.upcast_ref(), "leaky-type", "none");

        let parse = make("h264parse")?;
        let dec = make(decoder)?;
        match decoder {
            // Frame threading adds one frame of delay per thread.
            "avdec_h264" => {
                set_if_present(&dec, "max-threads", "1");
                set_if_present(&dec, "thread-type", "slice");
            }
            "nvh264dec" => set_if_present(&dec, "max-display-delay", "0"),
            _ => {}
        }
        // Decoded frames are safe to drop: keep only the newest one when the
        // UI is slow.
        let queue = make("queue")?;
        queue.set_property("max-size-buffers", 1u32);
        queue.set_property("max-size-bytes", 0u32);
        queue.set_property("max-size-time", 0u64);
        queue.set_property_from_str("leaky", "downstream");

        let mut chain: Vec<gst::Element> = vec![appsrc.clone().upcast(), parse, dec, queue];
        let paintable = match sink {
            SinkKind::Gtk => {
                let gtk_sink = make("gtk4paintablesink")?;
                let p = gtk_sink.property::<gdk::Paintable>("paintable");
                let has_gl = p.property::<Option<gdk::GLContext>>("gl-context").is_some();
                let video_sink = if has_gl && has_factory("glsinkbin") {
                    let bin = make("glsinkbin")?;
                    bin.set_property("sink", &gtk_sink);
                    bin
                } else {
                    // No GL: frames are uploaded from system memory.
                    debug!("no GL context for the video sink; converting on the CPU");
                    chain.push(make("videoconvert")?);
                    gtk_sink
                };
                set_if_present(&video_sink, "sync", "false");
                set_if_present(&video_sink, "qos", "false");
                chain.push(video_sink);
                Some(p)
            }
            #[cfg(test)]
            SinkKind::Probe(probe) => {
                let appsink = gst_app::AppSink::builder()
                    .sync(false)
                    .caps(&gst::Caps::builder("video/x-raw").build())
                    .callbacks(
                        gst_app::AppSinkCallbacks::builder()
                            .new_sample(move |sink| {
                                let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                                let size = sample.caps().and_then(|c| {
                                    let s = c.structure(0)?;
                                    Some((
                                        s.get::<i32>("width").ok()? as u32,
                                        s.get::<i32>("height").ok()? as u32,
                                    ))
                                });
                                if let Some(size) = size {
                                    probe.0.lock().unwrap().push(size);
                                }
                                Ok(gst::FlowSuccess::Ok)
                            })
                            .build(),
                    )
                    .build();
                chain.push(make("videoconvert")?);
                chain.push(appsink.upcast());
                None
            }
        };

        pipeline
            .add_many(&chain)
            // Translators: follows "The video cannot be shown: ".
            .map_err(|e| {
                gettext_f(
                    "could not assemble the video pipeline: {error}",
                    &[("error", &e)],
                )
            })?;
        gst::Element::link_many(&chain)
            // Translators: follows "The video cannot be shown: "; {decoder} is
            // the technical name of a video decoder.
            .map_err(|e| {
                gettext_f(
                    "could not connect the video pipeline ({decoder}): {error}",
                    &[("decoder", &decoder), ("error", &e)],
                )
            })?;

        // A live pipeline reports NO_PREROLL; an immediate failure means the
        // decoder cannot be used here (no device, missing driver).
        if let Err(e) = pipeline.set_state(gst::State::Playing) {
            let _ = pipeline.set_state(gst::State::Null);
            // Translators: follows "The video cannot be shown: "; {decoder} is
            // the technical name of a video decoder.
            return Err(gettext_f(
                "the decoder “{decoder}” did not start: {error}",
                &[("decoder", &decoder), ("error", &e)],
            ));
        }
        Ok(Self {
            pipeline,
            appsrc,
            decoder: decoder.to_owned(),
            paintable,
        })
    }

    /// Try each decoder in turn, skipping the ones in `exclude`.
    pub fn build_first(
        candidates: &[String],
        exclude: &[String],
        sink: impl Fn() -> SinkKind,
    ) -> Result<Self, String> {
        // Translators: follows "The video cannot be shown: ".
        let mut last = gettext("no video decoder is available");
        for name in candidates.iter().filter(|c| !exclude.contains(c)) {
            match Self::build(name, sink()) {
                Ok(p) => {
                    info!(decoder = %name, "video decoder selected");
                    return Ok(p);
                }
                Err(e) => {
                    warn!(decoder = %name, "decoder not usable: {e}");
                    last = e;
                }
            }
        }
        Err(last)
    }

    pub fn decoder(&self) -> &str {
        &self.decoder
    }

    /// The paintable to show ([`SinkKind::Gtk`] only).
    pub fn paintable(&self) -> Option<gdk::Paintable> {
        self.paintable.clone()
    }

    pub fn appsrc(&self) -> gst_app::AppSrc {
        self.appsrc.clone()
    }

    pub fn bus(&self) -> gst::Bus {
        self.pipeline.bus().expect("a pipeline has a bus")
    }

    pub fn stop(&self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Text of an error message from the bus, `None` for other messages.
pub fn bus_error(msg: &gst::Message) -> Option<String> {
    match msg.view() {
        gst::MessageView::Error(e) => Some(match e.debug() {
            Some(debug) => format!("{} ({debug})", e.error()),
            None => e.error().to_string(),
        }),
        _ => None,
    }
}

/// Hand-over point between the main thread (which builds pipelines) and the
/// reader thread (which pushes buffers).
#[derive(Default)]
pub struct FeederSlot {
    /// `(generation, appsrc)`; the generation changes with every new pipeline.
    inner: Mutex<(u64, Option<gst_app::AppSrc>)>,
    changed: Condvar,
}

impl FeederSlot {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A new pipeline is ready to be fed.
    pub fn set(&self, appsrc: gst_app::AppSrc) {
        let mut inner = self.inner.lock().unwrap();
        inner.0 += 1;
        inner.1 = Some(appsrc);
        self.changed.notify_all();
    }

    /// The pipeline is gone; packets are dropped until the next `set`.
    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.0 += 1;
        inner.1 = None;
        self.changed.notify_all();
    }

    fn current(&self) -> (u64, Option<gst_app::AppSrc>) {
        let inner = self.inner.lock().unwrap();
        (inner.0, inner.1.clone())
    }

    /// Wait until the slot changed after `generation` (a new pipeline, or
    /// the decision that there is none).
    fn wait_newer(&self, generation: u64, timeout: Duration) -> bool {
        let inner = self.inner.lock().unwrap();
        let (inner, _) = self
            .changed
            .wait_timeout_while(inner, timeout, |i| i.0 <= generation)
            .unwrap();
        inner.0 > generation
    }
}

/// Reader-thread side: turns the records of a mirror connection into decoder
/// input. Used by the mirror window and by the decode tests alike.
pub struct VideoRouter {
    slot: Arc<FeederSlot>,
    assembler: AccessUnitAssembler,
    generation: u64,
    /// Called for every `MirrorMeta`; must arrange for a new pipeline to be
    /// put into the slot (directly, or by asking the main thread).
    on_meta: Box<dyn FnMut(&MirrorMeta) + Send>,
    /// Called after a backlog was flushed: someone should ask the phone for
    /// a key frame.
    on_backlog: Option<Box<dyn FnMut() + Send>>,
    /// Since when the queue in front of the decoder has been too long.
    backlog_since: Option<std::time::Instant>,
    /// Frames were thrown away because there was no pipeline to feed.
    dropped: bool,
    pushed: u64,
}

impl VideoRouter {
    /// How long the reader waits for the main thread to build a pipeline
    /// before it carries on (frames are then dropped until one appears).
    const BUILD_TIMEOUT: Duration = Duration::from_secs(5);
    /// Encoded frames queued in front of the decoder before they are flushed
    /// when they stay there…
    const BACKLOG_MAX: u64 = 30;
    /// …for this long.
    const BACKLOG_PATIENCE: Duration = Duration::from_millis(1500);

    pub fn new(slot: Arc<FeederSlot>, on_meta: impl FnMut(&MirrorMeta) + Send + 'static) -> Self {
        Self {
            slot,
            assembler: AccessUnitAssembler::new(),
            generation: 0,
            on_meta: Box::new(on_meta),
            on_backlog: None,
            backlog_since: None,
            dropped: false,
            pushed: 0,
        }
    }

    /// What to do after encoded frames piled up in front of the decoder and
    /// were thrown away (typically: `ConfigureMirror{request_keyframe}`).
    pub fn on_backlog(mut self, f: impl FnMut() + Send + 'static) -> Self {
        self.on_backlog = Some(Box::new(f));
        self
    }

    /// Has the queue been longer than [`Self::BACKLOG_MAX`] for longer than
    /// [`Self::BACKLOG_PATIENCE`]?
    fn backlogged(&mut self, queued: u64, now: std::time::Instant) -> bool {
        if queued <= Self::BACKLOG_MAX {
            self.backlog_since = None;
            return false;
        }
        match self.backlog_since {
            Some(since) => now.duration_since(since) > Self::BACKLOG_PATIENCE,
            None => {
                self.backlog_since = Some(now);
                false
            }
        }
    }

    /// A new stream begins (first start, rotation, resize).
    pub fn meta(&mut self, meta: &MirrorMeta) {
        let before = self.slot.current().0;
        self.assembler.reset();
        (self.on_meta)(meta);
        if !self.slot.wait_newer(before, Self::BUILD_TIMEOUT) {
            warn!("no video pipeline for the new stream yet; dropping frames until there is one");
        }
    }

    /// One kind-2 record.
    pub fn video(&mut self, packet: VideoPacket) {
        let (generation, appsrc) = self.slot.current();
        if generation != self.generation {
            // A different pipeline than last time (decoder fallback): it has
            // to start at a key frame again.
            self.generation = generation;
            self.assembler.restart();
        }
        let Some(unit) = self.assembler.push(packet) else {
            return;
        };
        let Some(appsrc) = appsrc else {
            // Nothing to decode with; make sure decoding resumes on a key frame.
            self.assembler.restart();
            self.dropped = true;
            return;
        };
        if std::mem::take(&mut self.dropped) {
            // Frames were lost while there was no pipeline (it took too long
            // to build). A phone sends key frames only on request.
            self.assembler.restart();
            if let Some(f) = self.on_backlog.as_mut() {
                f();
            }
            return;
        }
        // The decoder cannot keep up (or stalled): what is queued is already
        // late. Throw it away and start again from a fresh key frame instead
        // of showing an ever older picture.
        // A short burst (the frames that arrived while the pipeline was
        // being built) is fine.
        if self.backlogged(appsrc.current_level_buffers(), std::time::Instant::now()) {
            self.backlog_since = None;
            warn!(
                queued = appsrc.current_level_buffers(),
                "video backlog: flushing and asking for a key frame"
            );
            let _ = appsrc.send_event(gst::event::FlushStart::new());
            let _ = appsrc.send_event(gst::event::FlushStop::new(true));
            self.assembler.restart();
            if let Some(f) = self.on_backlog.as_mut() {
                f();
            }
            return;
        }
        let buffer = gst::Buffer::from_mut_slice(unit.data);
        match appsrc.push_buffer(buffer) {
            Ok(_) => {
                self.pushed += 1;
                if self.pushed == 1 {
                    debug!("first video frame handed to the decoder");
                }
            }
            Err(e) => {
                debug!("decoder refused a buffer: {e:?}");
                self.assembler.restart();
            }
        }
    }

    /// Frames handed to a decoder so far.
    #[cfg(test)]
    pub fn pushed(&self) -> u64 {
        self.pushed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mirror::clips;
    use crate::mirror::framing::{read_records, MirrorRecord, ReadEnd};
    use std::io::Write;
    use std::ops::ControlFlow;
    use std::os::unix::net::UnixStream;
    use std::time::Instant;

    #[test]
    fn backlog_needs_to_persist() {
        let mut r = VideoRouter::new(FeederSlot::new(), |_| {});
        let t0 = Instant::now();
        assert!(!r.backlogged(10, t0));
        // A burst is tolerated…
        assert!(!r.backlogged(200, t0));
        assert!(!r.backlogged(120, t0 + Duration::from_millis(800)));
        // …and forgotten once the decoder caught up.
        assert!(!r.backlogged(5, t0 + Duration::from_millis(900)));
        assert!(!r.backlogged(40, t0 + Duration::from_millis(1000)));
        assert!(!r.backlogged(40, t0 + Duration::from_millis(2400)));
        // Still behind after the patience ran out.
        assert!(r.backlogged(40, t0 + Duration::from_millis(2600)));
    }

    #[test]
    fn decoder_order_rules() {
        assert_eq!(
            decoder_order(None, false),
            [
                "vah264dec",
                "nvh264dec",
                "v4l2slh264dec",
                "avdec_h264",
                "openh264dec"
            ]
        );
        assert_eq!(decoder_order(None, true), ["avdec_h264", "openh264dec"]);
        assert_eq!(
            decoder_order(Some("openh264dec"), true),
            ["openh264dec", "avdec_h264"]
        );
        assert_eq!(decoder_order(Some(" mydec "), true)[0], "mydec");
        assert_eq!(decoder_order(Some(""), true).len(), 2);
    }

    /// Run the mock phone's record stream (portrait clip, then a rotation to
    /// the landscape clip) through a socket, the record reader, the
    /// assembler and a real decode pipeline, and return the decoded sizes.
    fn decode_through_socket(decoder: &str) -> Vec<(u32, u32)> {
        init().expect("gstreamer");
        let (mut phone, desktop) = UnixStream::pair().unwrap();
        let writer = std::thread::spawn(move || {
            let mut pts = 0;
            for (clip, w, h) in [
                (
                    clips::PORTRAIT,
                    clips::PORTRAIT_SIZE.0,
                    clips::PORTRAIT_SIZE.1,
                ),
                (
                    clips::LANDSCAPE,
                    clips::LANDSCAPE_SIZE.0,
                    clips::LANDSCAPE_SIZE.1,
                ),
            ] {
                for record in clips::stream_records(clip, w, h, &mut pts) {
                    // Small writes, so records straddle reads.
                    for part in record.chunks(1000) {
                        phone.write_all(part).unwrap();
                    }
                }
            }
            // Dropping `phone` closes the connection.
        });

        let probe = FrameProbe::default();
        let slot = FeederSlot::new();
        /// A probe pipeline has no paintable, so nothing in it is bound to
        /// a thread.
        struct Sendable(Pipeline);
        // SAFETY: built with `SinkKind::Probe`: `paintable` is `None`, the
        // GStreamer objects are thread-safe.
        unsafe impl Send for Sendable {}
        let pipelines: Arc<Mutex<Vec<Sendable>>> = Arc::default();
        let mut router = {
            let slot = slot.clone();
            let probe = probe.clone();
            let pipelines = pipelines.clone();
            let decoder = decoder.to_owned();
            VideoRouter::new(slot.clone(), move |meta| {
                assert_eq!(meta.codec, tether_proto::v1::VideoCodec::H264 as i32);
                let p = Pipeline::build(&decoder, SinkKind::Probe(probe.clone()))
                    .expect("pipeline builds");
                slot.set(p.appsrc());
                // Keep the previous pipeline alive until its frames drained.
                pipelines.lock().unwrap().push(Sendable(p));
            })
        };
        let mut metas = 0;
        let end = read_records(desktop, |record| {
            match record {
                MirrorRecord::Meta(m) => {
                    metas += 1;
                    router.meta(&m);
                }
                MirrorRecord::Video(v) => router.video(v),
                MirrorRecord::Unknown(_) => {}
            }
            ControlFlow::Continue(())
        });
        writer.join().unwrap();
        assert_eq!(end, ReadEnd::Eof);
        assert_eq!(metas, 2);
        assert_eq!(router.pushed(), 180, "every access unit reached a decoder");

        // Drain: end-of-stream on every pipeline, then wait for EOS or error.
        let pipelines = pipelines.lock().unwrap();
        for p in pipelines.iter() {
            p.0.appsrc().end_of_stream().unwrap();
        }
        for p in pipelines.iter().map(|p| &p.0) {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                assert!(!left.is_zero(), "{decoder}: no EOS within 20 s");
                let Some(msg) = p
                    .bus()
                    .timed_pop(gst::ClockTime::from_mseconds(left.as_millis() as u64))
                else {
                    continue;
                };
                if let Some(err) = bus_error(&msg) {
                    panic!("{decoder}: pipeline error: {err}");
                }
                if matches!(msg.view(), gst::MessageView::Eos(_)) {
                    break;
                }
            }
        }
        let sizes = probe.0.lock().unwrap().clone();
        sizes
    }

    fn check_decoder(decoder: &str) {
        init().expect("gstreamer");
        if !has_factory(decoder) || !has_factory("h264parse") {
            eprintln!("skipping: {decoder} or h264parse is not installed");
            return;
        }
        // A hardware decoder may be installed without a device to run on.
        if HARDWARE_DECODERS.contains(&decoder) {
            if let Err(e) = Pipeline::build(decoder, SinkKind::Probe(FrameProbe::default())) {
                eprintln!("skipping: {decoder} does not start here: {e}");
                return;
            }
        }
        let sizes = decode_through_socket(decoder);
        let portrait = sizes.iter().filter(|s| **s == clips::PORTRAIT_SIZE).count();
        let landscape = sizes
            .iter()
            .filter(|s| **s == clips::LANDSCAPE_SIZE)
            .count();
        eprintln!("{decoder}: decoded {portrait} portrait + {landscape} landscape frames");
        assert_eq!(portrait + landscape, sizes.len(), "unexpected frame size");
        // The leaky queue in front of the sink may drop frames when the test
        // machine is slow, never invent them.
        assert!(
            portrait > 0 && portrait <= 90,
            "portrait frames: {portrait}"
        );
        assert!(
            landscape > 0 && landscape <= 90,
            "landscape frames: {landscape}"
        );
        // Order: all portrait frames come before the first landscape frame.
        let first_landscape = sizes
            .iter()
            .position(|s| *s == clips::LANDSCAPE_SIZE)
            .unwrap();
        assert!(sizes[..first_landscape]
            .iter()
            .all(|s| *s == clips::PORTRAIT_SIZE));
    }

    #[test]
    fn decodes_test_stream_with_avdec_h264() {
        check_decoder("avdec_h264");
    }

    #[test]
    fn decodes_test_stream_with_openh264dec() {
        check_decoder("openh264dec");
    }

    #[test]
    fn decodes_test_stream_with_nvh264dec() {
        check_decoder("nvh264dec");
    }

    #[test]
    fn required_plugins_are_reported() {
        init().expect("gstreamer");
        // On a machine with the documented runtime packages nothing is missing.
        if has_factory("h264parse") && !available_decoders(false).is_empty() {
            assert_eq!(missing_plugins(), None);
        } else {
            assert!(missing_plugins().unwrap().contains("Install "));
        }
        // The static sink is registered in-process.
        assert!(has_factory("gtk4paintablesink"));
    }

    #[test]
    fn missing_plugins_name_the_distribution_package() {
        use tether_distro::Family;
        assert_eq!(
            missing_plugins_message(Family::Debian, true, true, true),
            None
        );
        assert_eq!(
            missing_plugins_message(Family::Debian, false, false, true).unwrap(),
            "The video parser is not installed. Install the package “gstreamer1.0-plugins-bad”."
        );
        assert_eq!(
            missing_plugins_message(Family::Fedora, true, false, true).unwrap(),
            "No H.264 video decoder is installed. Install the package \
             “gstreamer1-plugin-openh264”."
        );
        assert_eq!(
            missing_plugins_message(Family::Arch, true, true, false).unwrap(),
            "A basic video component is not installed. Install the package “gst-plugins-base”."
        );
        assert_eq!(
            missing_plugins_message(Family::Other, false, true, true).unwrap(),
            "The video parser is not installed. Install the GStreamer bad plug-ins."
        );
    }
}
