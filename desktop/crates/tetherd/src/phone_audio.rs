// SPDX-License-Identifier: GPL-3.0-or-later
//! Phone audio playback (Milestone 4.2, ADR-0018): reads the helper's AUDIO
//! connection (`AudioMeta`, then Opus packets; shell.proto) and plays it
//! through GStreamer: `appsrc ! opusdec ! audioconvert ! audioresample !
//! pulsesink`, with `pipewiresink` and `autoaudiosink` as fallbacks.
//!
//! The GStreamer part sits behind the cargo feature `audio`; without it
//! [`SUPPORTED`] is false and [`play`] fails with a clear message.

use prost::Message;
use tether_i18n::{gettext, gettext_f};
use tether_proto::v1::{self as pb};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Whether this build can play phone audio.
pub const SUPPORTED: bool = cfg!(feature = "audio");

/// Shown as `PhoneAudioDetail` when [`SUPPORTED`] is false.
pub fn unsupported_detail() -> String {
    gettext("This build of tetherd has no audio support (built without the `audio` feature)")
}

/// Largest record accepted on an AUDIO connection.
pub const RECORD_MAX: usize = 1024 * 1024;

/// Record kinds (shell.proto "AUDIO connection framing").
pub const KIND_META: u8 = 1;
/// An Opus packet (or, with flag bit 0, the codec config).
pub const KIND_PACKET: u8 = 2;
/// Packet flag: codec config (`OpusHead`), not audio.
pub const FLAG_CONFIG: u8 = 1;

/// D-Bus / config name of an `AudioSource`.
pub fn source_name(source: i32) -> &'static str {
    match pb::AudioSource::try_from(source) {
        Ok(pb::AudioSource::Output) => "output",
        Ok(pb::AudioSource::Playback) => "playback",
        Ok(pb::AudioSource::PlaybackDup) => "playback_dup",
        _ => "",
    }
}

/// The helper ability an `AudioSource` needs.
pub fn source_ability(source: pb::AudioSource) -> &'static str {
    match source {
        pb::AudioSource::Output => "audio.output",
        pb::AudioSource::Playback => "audio.playback",
        pb::AudioSource::PlaybackDup => "audio.playback_dup",
        pb::AudioSource::Unspecified => "",
    }
}

/// Pick the capture source: the configured one (`phone_audio_source`), or
/// with `auto` the first the helper supports in the order output, playback,
/// playback_dup. `Err` carries the reason for `PhoneAudioState = unsupported`.
pub fn choose_source(configured: &str, abilities: &[String]) -> Result<pb::AudioSource, String> {
    let has = |s: pb::AudioSource| abilities.iter().any(|a| a == source_ability(s));
    let order = [
        pb::AudioSource::Output,
        pb::AudioSource::Playback,
        pb::AudioSource::PlaybackDup,
    ];
    match configured.trim() {
        "" | "auto" => order
            .into_iter()
            .find(|s| has(*s))
            .ok_or_else(|| gettext("This phone's Android build cannot capture its audio")),
        name => {
            let source = order
                .into_iter()
                .find(|s| source_name(*s as i32) == name)
                .ok_or_else(|| {
                    let value = format!("{name:?}");
                    // Translators: phone_audio_source is a key of the configuration file, {value} what it is set to.
                    gettext_f("Unknown phone_audio_source {value}", &[("value", &value)])
                })?;
            if has(source) {
                Ok(source)
            } else {
                let value = format!("{name:?}");
                // Translators: {value} is what the key phone_audio_source of the configuration file is set to.
                Err(gettext_f(
                    "The audio source {value} does not work on this phone (phone_audio_source)",
                    &[("value", &value)],
                ))
            }
        }
    }
}

/// Read one `u8 kind, u32 big-endian length, payload` record.
pub async fn read_record<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    r.read_exact(&mut head).await?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > RECORD_MAX {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("audio record of {len} bytes"),
        ));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await?;
    Ok((head[0], payload))
}

/// Split a packet record into presentation time (µs), flags and data.
pub fn split_packet(payload: &[u8]) -> Option<(u64, u8, &[u8])> {
    if payload.len() < 9 {
        return None;
    }
    let pts = u64::from_be_bytes(payload[..8].try_into().ok()?);
    Some((pts, payload[8], &payload[9..]))
}

/// Where decoded audio goes. Implemented by the GStreamer pipeline, and by
/// a counter in tests.
pub trait Output: Send + 'static {
    /// Queue one Opus packet.
    fn push(&mut self, pts_us: u64, packet: &[u8]) -> Result<(), String>;
}

/// Read an AUDIO connection until it ends. `open` builds the output from
/// the stream's `AudioMeta` (it may block; it runs on a blocking thread);
/// `playing` is called once it exists. `Ok` = the peer closed the stream.
pub async fn play<R, O, F>(
    mut stream: R,
    open: F,
    playing: impl FnOnce(&pb::AudioMeta),
) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    O: Output,
    F: FnOnce(pb::AudioMeta) -> Result<O, String> + Send + 'static,
{
    let first = tokio::time::timeout(std::time::Duration::from_secs(10), read_record(&mut stream))
        .await
        .map_err(|_| "the phone sent no audio".to_string())?
        .map_err(|e| format!("audio connection: {e}"))?;
    let meta = match first {
        (KIND_META, payload) => {
            pb::AudioMeta::decode(payload.as_slice()).map_err(|e| format!("bad AudioMeta: {e}"))?
        }
        (kind, _) => return Err(format!("audio stream started with record kind {kind}")),
    };
    if meta.codec != "opus" {
        return Err(format!("unsupported audio codec {:?}", meta.codec));
    }
    let for_open = meta.clone();
    let mut out = tokio::task::spawn_blocking(move || open(for_open))
        .await
        .map_err(|e| format!("audio output: {e}"))??;
    playing(&meta);
    let result = loop {
        match read_record(&mut stream).await {
            Ok((KIND_PACKET, payload)) => {
                let Some((pts, flags, data)) = split_packet(&payload) else {
                    break Err("short audio packet".to_string());
                };
                // The decoder gets its configuration from the caps.
                if flags & FLAG_CONFIG != 0 || data.is_empty() {
                    continue;
                }
                if let Err(e) = out.push(pts, data) {
                    break Err(e);
                }
            }
            // Unknown record kinds are skipped.
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break Ok(()),
            Err(e) => break Err(format!("audio connection: {e}")),
        }
    };
    // Stopping a pipeline can block for a moment.
    tokio::task::spawn_blocking(move || drop(out));
    result
}

/// The output of a build without the `audio` feature: cannot be created.
#[cfg(not(feature = "audio"))]
pub struct Playback;

#[cfg(not(feature = "audio"))]
impl Playback {
    /// Always fails.
    pub fn open(_stream_name: &str, _meta: &pb::AudioMeta) -> Result<Self, String> {
        Err(unsupported_detail())
    }
}

#[cfg(not(feature = "audio"))]
impl Output for Playback {
    fn push(&mut self, _pts_us: u64, _packet: &[u8]) -> Result<(), String> {
        Err(unsupported_detail())
    }
}

#[cfg(feature = "audio")]
pub use gst_out::Playback;

#[cfg(feature = "audio")]
mod gst_out {
    use super::{pb, Output};
    use gst::prelude::*;
    use tether_i18n::gettext_f;
    use tracing::{debug, info};

    /// Sinks in order of preference (docs/notes/m4-research-desktop.md C.1).
    const SINKS: &[(&str, &str)] = &[
        (
            "pulsesink",
            "pulsesink name=sink buffer-time=40000 latency-time=10000",
        ),
        ("pipewiresink", "pipewiresink name=sink"),
        ("autoaudiosink", "autoaudiosink name=sink"),
    ];

    /// A running `appsrc ! opusdec ! … ! sink` pipeline.
    pub struct Playback {
        pub(super) pipeline: gst::Pipeline,
        src: gst_app::AppSrc,
        bus: gst::Bus,
    }

    impl Playback {
        /// Build and start the pipeline on the first sink that opens.
        /// `stream_name` is what the user sees in their mixer.
        pub fn open(stream_name: &str, meta: &pb::AudioMeta) -> Result<Self, String> {
            gst::init().map_err(|e| format!("GStreamer: {e}"))?;
            if gst::ElementFactory::find("opusdec").is_none() {
                let package =
                    tether_distro::family().what_to_install(tether_distro::Component::GstBase);
                // Translators: {package} is the name of a package, or a description of what to install.
                return Err(gettext_f(
                    "The GStreamer Opus decoder is missing (install {package})",
                    &[("package", &package)],
                ));
            }
            let mut last = "no audio sink element is installed".to_string();
            for (factory, desc) in SINKS {
                if gst::ElementFactory::find(factory).is_none() {
                    continue;
                }
                match Self::with_sink(desc, stream_name, meta) {
                    Ok(p) => {
                        info!("phone audio plays through {factory} as {stream_name:?}");
                        return Ok(p);
                    }
                    Err(e) => {
                        debug!("phone audio: {factory} did not start: {e}");
                        last = format!("{factory}: {e}");
                    }
                }
            }
            Err(gettext_f(
                "No audio output could be opened ({error})",
                &[("error", &last)],
            ))
        }

        /// Build the pipeline with the given sink description and start it.
        pub(super) fn with_sink(
            sink: &str,
            stream_name: &str,
            meta: &pb::AudioMeta,
        ) -> Result<Self, String> {
            gst::init().map_err(|e| format!("GStreamer: {e}"))?;
            // Live source stamped on arrival; at most 200 ms may queue up
            // before old audio is dropped, so latency cannot build up.
            let desc = format!(
                "appsrc name=src is-live=true format=time do-timestamp=true \
                 max-time=200000000 leaky-type=downstream \
                 ! opusdec plc=true ! audioconvert ! audioresample ! {sink}"
            );
            let pipeline = gst::parse::launch(&desc)
                .map_err(|e| e.to_string())?
                .downcast::<gst::Pipeline>()
                .map_err(|_| "not a pipeline".to_string())?;
            let src = pipeline
                .by_name("src")
                .and_then(|e| e.downcast::<gst_app::AppSrc>().ok())
                .ok_or_else(|| "no appsrc".to_string())?;
            let channels = if meta.channels == 0 { 2 } else { meta.channels };
            let rate = if meta.sample_rate == 0 {
                48000
            } else {
                meta.sample_rate
            };
            src.set_caps(Some(
                &gst::Caps::builder("audio/x-opus")
                    .field("channel-mapping-family", 0i32)
                    .field("channels", channels as i32)
                    .field("rate", rate as i32)
                    .build(),
            ));
            if let Some(sink) = pipeline.by_name("sink") {
                if sink.find_property("client-name").is_some() {
                    sink.set_property("client-name", "Tetheron");
                }
                if sink.find_property("stream-properties").is_some() {
                    let props = gst::Structure::builder("props")
                        .field("media.name", stream_name)
                        .field("media.role", "Music")
                        .field("application.name", "Tetheron")
                        .field("application.icon-name", "org.tether.Tether")
                        .field("node.name", "tether_phone_audio")
                        .field("node.description", stream_name)
                        .build();
                    sink.set_property("stream-properties", props);
                }
            }
            let bus = pipeline.bus().ok_or_else(|| "no bus".to_string())?;
            let fail = |pipeline: &gst::Pipeline, bus: &gst::Bus, what: &str| {
                let detail = bus_error(bus).unwrap_or_else(|| what.to_string());
                let _ = pipeline.set_state(gst::State::Null);
                detail
            };
            // Devices are opened on the way to READY.
            if pipeline.set_state(gst::State::Ready).is_err() {
                return Err(fail(&pipeline, &bus, "the sink did not open"));
            }
            if pipeline.set_state(gst::State::Playing).is_err() {
                return Err(fail(&pipeline, &bus, "the pipeline did not start"));
            }
            Ok(Self { pipeline, src, bus })
        }
    }

    fn bus_error(bus: &gst::Bus) -> Option<String> {
        let msg = bus.pop_filtered(&[gst::MessageType::Error])?;
        match msg.view() {
            gst::MessageView::Error(e) => Some(e.error().to_string()),
            _ => None,
        }
    }

    impl Output for Playback {
        fn push(&mut self, _pts_us: u64, packet: &[u8]) -> Result<(), String> {
            if let Some(e) = bus_error(&self.bus) {
                return Err(e);
            }
            let buffer = gst::Buffer::from_slice(packet.to_vec());
            self.src
                .push_buffer(buffer)
                .map(|_| ())
                .map_err(|e| format!("audio pipeline: {e:?}"))
        }
    }

    impl Drop for Playback {
        fn drop(&mut self) {
            let _ = self.pipeline.set_state(gst::State::Null);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Encode a test tone with the Opus encoder element; `None` when
        /// the elements are not installed.
        fn opus_packets(count: usize) -> Option<Vec<Vec<u8>>> {
            gst::init().ok()?;
            for element in ["opusenc", "opusdec", "audiotestsrc", "appsink"] {
                if gst::ElementFactory::find(element).is_none() {
                    eprintln!("skipping: GStreamer element {element} is not installed");
                    return None;
                }
            }
            let pipeline = gst::parse::launch(&format!(
                "audiotestsrc num-buffers={count} samplesperbuffer=960 \
                 ! audio/x-raw,rate=48000,channels=2 \
                 ! opusenc frame-size=20 ! appsink name=out sync=false"
            ))
            .ok()?
            .downcast::<gst::Pipeline>()
            .ok()?;
            let sink = pipeline
                .by_name("out")?
                .downcast::<gst_app::AppSink>()
                .ok()?;
            pipeline.set_state(gst::State::Playing).ok()?;
            let mut packets = Vec::new();
            while let Ok(sample) = sink.pull_sample() {
                let buffer = sample.buffer()?;
                // Stream headers are not packets.
                if buffer.flags().contains(gst::BufferFlags::HEADER) {
                    continue;
                }
                packets.push(buffer.map_readable().ok()?.to_vec());
            }
            let _ = pipeline.set_state(gst::State::Null);
            Some(packets)
        }

        #[test]
        fn decodes_real_opus_packets() {
            let Some(packets) = opus_packets(50) else {
                return;
            };
            assert!(packets.len() >= 40, "{} packets", packets.len());
            let meta = pb::AudioMeta {
                codec: "opus".into(),
                sample_rate: 48000,
                channels: 2,
                source: pb::AudioSource::Output as i32,
            };
            let mut out = Playback::with_sink(
                "audio/x-raw,format=S16LE,rate=48000,channels=2 ! appsink name=sink sync=false",
                "Tetheron: test",
                &meta,
            )
            .expect("pipeline starts");
            let sink = out
                .pipeline
                .by_name("sink")
                .unwrap()
                .downcast::<gst_app::AppSink>()
                .unwrap();
            for (i, p) in packets.iter().enumerate() {
                out.push(i as u64 * 20_000, p).unwrap();
            }
            // 20 ms of 48 kHz stereo S16 is 3840 bytes per packet.
            let mut pcm = 0usize;
            while pcm < 3840 * 30 {
                let sample = sink
                    .try_pull_sample(gst::ClockTime::from_seconds(5))
                    .expect("decoded audio arrives");
                pcm += sample.buffer().unwrap().size();
            }
            assert!(pcm >= 3840 * 30);
            // Garbage does not kill the pipeline at push time.
            out.push(0, &[0xff, 0xff, 0xff]).ok();
        }

        #[test]
        fn a_missing_sink_is_an_error() {
            if gst::init().is_err() {
                return;
            }
            let meta = pb::AudioMeta::default();
            assert!(Playback::with_sink("nosuchsinkelement name=sink", "x", &meta).is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Pushed = Vec<(u64, Vec<u8>)>;
    struct Count(std::sync::Arc<std::sync::Mutex<Pushed>>);
    impl Output for Count {
        fn push(&mut self, pts_us: u64, packet: &[u8]) -> Result<(), String> {
            if packet == b"boom" {
                return Err("sink went away".into());
            }
            self.0.lock().unwrap().push((pts_us, packet.to_vec()));
            Ok(())
        }
    }

    fn record(kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![kind];
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn packet(pts: u64, flags: u8, data: &[u8]) -> Vec<u8> {
        let mut p = pts.to_be_bytes().to_vec();
        p.push(flags);
        p.extend_from_slice(data);
        record(KIND_PACKET, &p)
    }

    fn meta(codec: &str) -> Vec<u8> {
        record(
            KIND_META,
            &pb::AudioMeta {
                codec: codec.into(),
                sample_rate: 48000,
                channels: 2,
                source: pb::AudioSource::Playback as i32,
            }
            .encode_to_vec(),
        )
    }

    #[tokio::test]
    async fn reads_meta_and_packets_until_the_stream_ends() {
        let mut wire = meta("opus");
        wire.extend(packet(0, FLAG_CONFIG, b"OpusHead"));
        wire.extend(packet(0, 0, b"one"));
        wire.extend(record(9, b"future record kind"));
        wire.extend(packet(20_000, 0, b"two"));
        let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = got.clone();
        let mut seen_source = 0;
        let r = play(
            wire.as_slice(),
            move |m| {
                assert_eq!(m.channels, 2);
                Ok(Count(sink))
            },
            |m| seen_source = m.source,
        )
        .await;
        assert_eq!(r, Ok(()));
        assert_eq!(seen_source, pb::AudioSource::Playback as i32);
        assert_eq!(
            *got.lock().unwrap(),
            vec![(0, b"one".to_vec()), (20_000, b"two".to_vec())]
        );
    }

    #[tokio::test]
    async fn errors_are_reported() {
        // Wrong codec.
        let wire = meta("aac");
        let r = play(wire.as_slice(), |_| Ok(Count(Default::default())), |_| {}).await;
        assert!(r.unwrap_err().contains("aac"));
        // No meta first.
        let wire = packet(0, 0, b"x");
        let r = play(wire.as_slice(), |_| Ok(Count(Default::default())), |_| {}).await;
        assert!(r.is_err());
        // The output cannot be opened.
        let wire = meta("opus");
        let r = play(
            wire.as_slice(),
            |_| Err::<Count, _>("no sink".to_string()),
            |_| panic!("not playing"),
        )
        .await;
        assert_eq!(r, Err("no sink".into()));
        // The output fails later.
        let mut wire = meta("opus");
        wire.extend(packet(0, 0, b"boom"));
        let r = play(wire.as_slice(), |_| Ok(Count(Default::default())), |_| {}).await;
        assert_eq!(r, Err("sink went away".into()));
        // Truncated record.
        let mut wire = meta("opus");
        wire.extend(&[KIND_PACKET, 0, 0, 0, 3, 1]);
        let r = play(wire.as_slice(), |_| Ok(Count(Default::default())), |_| {}).await;
        assert_eq!(r, Ok(()), "a stream cut mid-record is an end of stream");
        // Oversized record.
        let mut big = &[KIND_PACKET, 0x7f, 0, 0, 0][..];
        assert!(read_record(&mut big).await.is_err());
        assert!(split_packet(&[0; 8]).is_none());
    }

    #[test]
    fn source_choice() {
        let abilities = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let all = abilities(&["audio.output", "audio.playback", "audio.playback_dup"]);
        assert_eq!(choose_source("auto", &all), Ok(pb::AudioSource::Output));
        assert_eq!(choose_source("", &all), Ok(pb::AudioSource::Output));
        assert_eq!(
            choose_source("auto", &abilities(&["mirror.main", "audio.playback_dup"])),
            Ok(pb::AudioSource::PlaybackDup)
        );
        assert_eq!(
            choose_source("playback", &all),
            Ok(pb::AudioSource::Playback)
        );
        assert!(choose_source("auto", &abilities(&["mirror.main"])).is_err());
        assert!(choose_source("output", &abilities(&["audio.playback"])).is_err());
        assert!(choose_source("loud", &all).is_err());
        assert_eq!(
            source_name(pb::AudioSource::PlaybackDup as i32),
            "playback_dup"
        );
        assert_eq!(source_name(0), "");
    }
}
