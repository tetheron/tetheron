// SPDX-License-Identifier: GPL-3.0-or-later
//! Record framing of a MIRROR connection (`proto/tether/v1/shell.proto`):
//! both directions carry `u8 kind, u32 big-endian length, payload`.
//!
//! * kind 1, phone → desktop: `MirrorMeta` (protobuf), before the first video
//!   packet and again whenever the stream restarts with a new size.
//! * kind 2, phone → desktop: video packet: `u64` big-endian presentation
//!   time in microseconds, `u8` flags (bit 0 codec config, bit 1 key frame),
//!   then one Annex-B access unit (or the codec config NALs).
//! * kind 3, desktop → phone: `InputEvent` (protobuf).
//!
//! Everything here is plain byte handling without GTK or GStreamer, so the
//! mock backend and the unit tests use the same code as the mirror window.

use std::io::Read;
use std::ops::ControlFlow;

use prost::Message;
use tether_proto::v1::{InputEvent, MirrorMeta};

pub const KIND_META: u8 = 1;
pub const KIND_VIDEO: u8 = 2;
pub const KIND_INPUT: u8 = 3;

/// Bytes before the payload: kind + length.
pub const HEADER_LEN: usize = 5;
/// Bytes of a video payload before the access unit: PTS + flags.
pub const VIDEO_HEADER_LEN: usize = 9;
/// Largest payload accepted. A key frame of a 4K stream stays far below this;
/// anything larger means the stream is out of step.
pub const MAX_PAYLOAD: usize = 16 * 1024 * 1024;

pub const FLAG_CONFIG: u8 = 1;
pub const FLAG_KEY: u8 = 2;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FramingError {
    #[error("record of {0} bytes exceeds the limit")]
    TooLarge(usize),
    #[error("malformed {0} record")]
    Malformed(&'static str),
}

/// One raw record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub kind: u8,
    pub payload: Vec<u8>,
}

/// Frame a payload.
pub fn encode_record(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.push(kind);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// Incremental parser: feed whatever `read()` returned, take out complete
/// records. Partial headers and payloads stay buffered.
#[derive(Debug, Default)]
pub struct RecordParser {
    buf: Vec<u8>,
    /// Start of unconsumed data in `buf`.
    start: usize,
}

impl RecordParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, data: &[u8]) {
        // Drop consumed bytes before growing, so the buffer stays about one
        // record long.
        if self.start > 0 && (self.start == self.buf.len() || self.start >= 64 * 1024) {
            self.buf.drain(..self.start);
            self.start = 0;
        }
        self.buf.extend_from_slice(data);
    }

    /// Bytes buffered but not yet returned as a record.
    #[cfg(test)]
    pub fn pending(&self) -> usize {
        self.buf.len() - self.start
    }

    /// The next complete record, `Ok(None)` when more bytes are needed.
    pub fn next_record(&mut self) -> Result<Option<Record>, FramingError> {
        let avail = &self.buf[self.start..];
        if avail.len() < HEADER_LEN {
            return Ok(None);
        }
        let kind = avail[0];
        let len = u32::from_be_bytes([avail[1], avail[2], avail[3], avail[4]]) as usize;
        if len > MAX_PAYLOAD {
            return Err(FramingError::TooLarge(len));
        }
        if avail.len() < HEADER_LEN + len {
            return Ok(None);
        }
        let payload = avail[HEADER_LEN..HEADER_LEN + len].to_vec();
        self.start += HEADER_LEN + len;
        Ok(Some(Record { kind, payload }))
    }
}

/// Payload of a kind-2 record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VideoPacket {
    pub pts_us: u64,
    /// Codec config NALs (SPS/PPS), not a frame.
    pub config: bool,
    pub key: bool,
    /// Annex-B bytes.
    pub data: Vec<u8>,
}

impl VideoPacket {
    pub fn parse(payload: &[u8]) -> Result<Self, FramingError> {
        if payload.len() < VIDEO_HEADER_LEN {
            return Err(FramingError::Malformed("video"));
        }
        let mut pts = [0u8; 8];
        pts.copy_from_slice(&payload[..8]);
        let flags = payload[8];
        Ok(Self {
            pts_us: u64::from_be_bytes(pts),
            config: flags & FLAG_CONFIG != 0,
            key: flags & FLAG_KEY != 0,
            data: payload[VIDEO_HEADER_LEN..].to_vec(),
        })
    }

    /// The kind-2 payload (without the record header).
    pub fn to_payload(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(VIDEO_HEADER_LEN + self.data.len());
        out.extend_from_slice(&self.pts_us.to_be_bytes());
        let mut flags = 0;
        if self.config {
            flags |= FLAG_CONFIG;
        }
        if self.key {
            flags |= FLAG_KEY;
        }
        out.push(flags);
        out.extend_from_slice(&self.data);
        out
    }

    /// The complete kind-2 record.
    pub fn to_record(&self) -> Vec<u8> {
        encode_record(KIND_VIDEO, &self.to_payload())
    }
}

/// A decoded record travelling phone → desktop.
#[derive(Debug, Clone, PartialEq)]
pub enum MirrorRecord {
    Meta(MirrorMeta),
    Video(VideoPacket),
    /// A kind this build does not know; skipped.
    Unknown(u8),
}

pub fn decode_record(record: &Record) -> Result<MirrorRecord, FramingError> {
    match record.kind {
        KIND_META => MirrorMeta::decode(record.payload.as_slice())
            .map(MirrorRecord::Meta)
            .map_err(|_| FramingError::Malformed("meta")),
        KIND_VIDEO => VideoPacket::parse(&record.payload).map(MirrorRecord::Video),
        other => Ok(MirrorRecord::Unknown(other)),
    }
}

/// The complete kind-1 record for a `MirrorMeta` (used by the mock phone).
pub fn encode_meta(meta: &MirrorMeta) -> Vec<u8> {
    encode_record(KIND_META, &meta.encode_to_vec())
}

/// The complete kind-3 record for an input event.
pub fn encode_input(event: &InputEvent) -> Vec<u8> {
    encode_record(KIND_INPUT, &event.encode_to_vec())
}

/// Decode a kind-3 payload (used by the mock phone and tests).
pub fn decode_input(payload: &[u8]) -> Result<InputEvent, FramingError> {
    InputEvent::decode(payload).map_err(|_| FramingError::Malformed("input"))
}

/// Why [`read_records`] returned.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadEnd {
    /// The other side closed the connection.
    Eof,
    /// The callback asked to stop.
    Stopped,
    Io(std::io::ErrorKind),
    Framing(FramingError),
}

/// Blocking read loop: parse records from `reader` and hand each one to
/// `on_record` until the stream ends, breaks, or the callback returns
/// `Break`. Unknown kinds are skipped.
pub fn read_records(
    mut reader: impl Read,
    mut on_record: impl FnMut(MirrorRecord) -> ControlFlow<()>,
) -> ReadEnd {
    let mut parser = RecordParser::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        loop {
            match parser.next_record() {
                Ok(Some(record)) => match decode_record(&record) {
                    Ok(MirrorRecord::Unknown(_)) => {}
                    Ok(decoded) => {
                        if on_record(decoded).is_break() {
                            return ReadEnd::Stopped;
                        }
                    }
                    Err(e) => return ReadEnd::Framing(e),
                },
                Ok(None) => break,
                Err(e) => return ReadEnd::Framing(e),
            }
        }
        match reader.read(&mut chunk) {
            Ok(0) => return ReadEnd::Eof,
            Ok(n) => parser.push(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return ReadEnd::Io(e.kind()),
        }
    }
}

/// Merges codec-config packets into the frame that follows them, so the
/// decoder gets `SPS PPS IDR` in one buffer and the parser can run with
/// access-unit alignment (no extra frame of latency).
#[derive(Debug, Default)]
pub struct AccessUnitAssembler {
    config: Vec<u8>,
    /// Frames are dropped until the first key frame (a decoder cannot start
    /// on a P-frame).
    started: bool,
}

impl AccessUnitAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget the stream state (new `MirrorMeta`: a new stream begins).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Wait for the next key frame again (a new decoder takes over); the
    /// parameter sets seen so far are kept.
    pub fn restart(&mut self) {
        self.started = false;
    }

    /// Returns the buffer to decode, if this packet completes one.
    pub fn push(&mut self, packet: VideoPacket) -> Option<VideoPacket> {
        if packet.config {
            self.config = packet.data;
            return None;
        }
        if !self.started {
            if !packet.key {
                return None;
            }
            self.started = true;
        }
        if packet.key && !self.config.is_empty() {
            // Repeat the parameter sets in front of every key frame: cheap,
            // and it lets a rebuilt decoder start at any key frame.
            let mut data = Vec::with_capacity(self.config.len() + packet.data.len());
            data.extend_from_slice(&self.config);
            data.extend_from_slice(&packet.data);
            return Some(VideoPacket { data, ..packet });
        }
        Some(packet)
    }
}

// --- Annex-B helpers ---------------------------------------------------------

/// Byte ranges of the NAL units in an Annex-B buffer, each including its
/// start code (`00 00 01` or `00 00 00 01`).
pub fn nal_ranges(data: &[u8]) -> Vec<std::ops::Range<usize>> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            // Include a preceding zero (4-byte start code).
            let begin = if i > 0 && data[i - 1] == 0 { i - 1 } else { i };
            starts.push((begin, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (n, (begin, _)) in starts.iter().enumerate() {
        let end = starts.get(n + 1).map_or(data.len(), |(b, _)| *b);
        out.push(*begin..end);
    }
    out
}

/// H.264 `nal_unit_type` of a NAL that starts with a start code.
pub fn nal_type(nal: &[u8]) -> u8 {
    let header = if nal.starts_with(&[0, 0, 0, 1]) {
        nal.get(4)
    } else {
        nal.get(3)
    };
    header.map_or(0, |b| b & 0x1f)
}

const NAL_IDR: u8 = 5;
const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;
const NAL_AUD: u8 = 9;

/// One access unit of an elementary stream, split the way an Android
/// `MediaCodec` encoder reports it: parameter sets apart from the frame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccessUnit {
    /// SPS/PPS NALs (empty when the unit carries none).
    pub config: Vec<u8>,
    /// The remaining NALs.
    pub frame: Vec<u8>,
    pub key: bool,
}

/// Split an H.264 Annex-B elementary stream that has access-unit delimiters
/// (`x264enc aud=true`) into access units.
pub fn split_access_units(stream: &[u8]) -> Vec<AccessUnit> {
    let mut units: Vec<AccessUnit> = Vec::new();
    let mut current: Option<AccessUnit> = None;
    for range in nal_ranges(stream) {
        let nal = &stream[range];
        let kind = nal_type(nal);
        if kind == NAL_AUD {
            if let Some(done) = current.take() {
                if !done.frame.is_empty() {
                    units.push(done);
                }
            }
            current = Some(AccessUnit::default());
            continue;
        }
        let unit = current.get_or_insert_with(AccessUnit::default);
        match kind {
            NAL_SPS | NAL_PPS => unit.config.extend_from_slice(nal),
            _ => {
                if kind == NAL_IDR {
                    unit.key = true;
                }
                unit.frame.extend_from_slice(nal);
            }
        }
    }
    if let Some(done) = current {
        if !done.frame.is_empty() {
            units.push(done);
        }
    }
    units
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_proto::v1::{input_event, InputKey, InputPaste, InputTouch, VideoCodec};

    fn meta(w: u32, h: u32) -> MirrorMeta {
        MirrorMeta {
            codec: VideoCodec::H264 as i32,
            width: w,
            height: h,
            rotation: 0,
            display_id: 0,
        }
    }

    fn packet(pts: u64, config: bool, key: bool, data: &[u8]) -> VideoPacket {
        VideoPacket {
            pts_us: pts,
            config,
            key,
            data: data.to_vec(),
        }
    }

    #[test]
    fn record_round_trip() {
        let bytes = encode_record(KIND_VIDEO, b"hello");
        assert_eq!(bytes, [2, 0, 0, 0, 5, b'h', b'e', b'l', b'l', b'o']);
        let mut p = RecordParser::new();
        p.push(&bytes);
        let r = p.next_record().unwrap().unwrap();
        assert_eq!(r.kind, KIND_VIDEO);
        assert_eq!(r.payload, b"hello");
        assert_eq!(p.next_record().unwrap(), None);
        assert_eq!(p.pending(), 0);
        // Empty payloads are legal.
        p.push(&encode_record(9, b""));
        assert_eq!(
            p.next_record().unwrap(),
            Some(Record {
                kind: 9,
                payload: vec![]
            })
        );
    }

    #[test]
    fn partial_reads_at_every_split_point() {
        let mut stream = encode_meta(&meta(1080, 2340));
        stream.extend(packet(1_000, true, false, &[0, 0, 0, 1, 0x67, 1, 2]).to_record());
        stream.extend(packet(33_000, false, true, &[0, 0, 0, 1, 0x65, 9, 9, 9]).to_record());
        for split in 0..=stream.len() {
            let mut p = RecordParser::new();
            let mut got = Vec::new();
            for part in [&stream[..split], &stream[split..]] {
                p.push(part);
                while let Some(r) = p.next_record().unwrap() {
                    got.push(decode_record(&r).unwrap());
                }
            }
            assert_eq!(got.len(), 3, "split at {split}");
            assert_eq!(got[0], MirrorRecord::Meta(meta(1080, 2340)));
            assert!(matches!(&got[1], MirrorRecord::Video(v) if v.config && v.pts_us == 1_000));
            assert!(matches!(&got[2], MirrorRecord::Video(v) if v.key && v.data.len() == 8));
            assert_eq!(p.pending(), 0);
        }
        // Byte by byte.
        let mut p = RecordParser::new();
        let mut n = 0;
        for b in &stream {
            p.push(std::slice::from_ref(b));
            while p.next_record().unwrap().is_some() {
                n += 1;
            }
        }
        assert_eq!(n, 3);
    }

    #[test]
    fn oversized_and_malformed_records_are_errors() {
        let mut p = RecordParser::new();
        let mut header = vec![KIND_VIDEO];
        header.extend_from_slice(&(MAX_PAYLOAD as u32 + 1).to_be_bytes());
        p.push(&header);
        assert_eq!(
            p.next_record(),
            Err(FramingError::TooLarge(MAX_PAYLOAD + 1))
        );
        // A video payload shorter than its fixed header.
        let r = Record {
            kind: KIND_VIDEO,
            payload: vec![0; 8],
        };
        assert_eq!(decode_record(&r), Err(FramingError::Malformed("video")));
        let r = Record {
            kind: KIND_META,
            payload: vec![0xff, 0xff, 0xff],
        };
        assert_eq!(decode_record(&r), Err(FramingError::Malformed("meta")));
        let r = Record {
            kind: 77,
            payload: vec![1],
        };
        assert_eq!(decode_record(&r), Ok(MirrorRecord::Unknown(77)));
    }

    #[test]
    fn video_packet_layout() {
        let p = packet(0x0102_0304_0506_0708, false, true, &[0xaa, 0xbb]);
        let payload = p.to_payload();
        assert_eq!(
            payload,
            [1, 2, 3, 4, 5, 6, 7, 8, FLAG_KEY, 0xaa, 0xbb],
            "u64 BE pts, flags, data"
        );
        assert_eq!(VideoPacket::parse(&payload).unwrap(), p);
        let both = packet(7, true, true, &[]);
        assert_eq!(both.to_payload()[8], FLAG_CONFIG | FLAG_KEY);
        assert_eq!(VideoPacket::parse(&both.to_payload()).unwrap(), both);
    }

    #[test]
    fn input_records_round_trip() {
        let events = [
            InputEvent {
                event: Some(input_event::Event::Touch(InputTouch {
                    action: 1,
                    pointer_id: 0,
                    x: 12.5,
                    y: 99.0,
                    frame_w: 1080,
                    frame_h: 2340,
                    pressure: 1.0,
                    mouse: false,
                    buttons: 0,
                })),
            },
            InputEvent {
                event: Some(input_event::Event::Key(InputKey {
                    action: 2,
                    keycode: 4,
                    meta_state: 0x1000,
                    repeat: 0,
                })),
            },
            InputEvent {
                event: Some(input_event::Event::Paste(InputPaste {
                    text: "héllo".into(),
                })),
            },
        ];
        let mut p = RecordParser::new();
        for e in &events {
            p.push(&encode_input(e));
        }
        for e in &events {
            let r = p.next_record().unwrap().unwrap();
            assert_eq!(r.kind, KIND_INPUT);
            assert_eq!(&decode_input(&r.payload).unwrap(), e);
        }
    }

    #[test]
    fn read_loop_handles_short_reads_eof_and_stop() {
        /// Hands out at most three bytes per read.
        struct Trickle(std::io::Cursor<Vec<u8>>);
        impl Read for Trickle {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = buf.len().min(3);
                self.0.read(&mut buf[..n])
            }
        }
        let mut stream = encode_meta(&meta(360, 800));
        stream.extend(encode_record(42, b"future kind"));
        for i in 0..5 {
            stream.extend(packet(i, false, i == 0, &[i as u8; 10]).to_record());
        }
        let mut seen = Vec::new();
        let end = read_records(Trickle(std::io::Cursor::new(stream.clone())), |r| {
            seen.push(r);
            ControlFlow::Continue(())
        });
        assert_eq!(end, ReadEnd::Eof);
        assert_eq!(seen.len(), 6, "meta + 5 frames, unknown kind skipped");

        let mut count = 0;
        let end = read_records(std::io::Cursor::new(stream), |_| {
            count += 1;
            if count == 2 {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        assert_eq!(end, ReadEnd::Stopped);

        let mut bad = vec![KIND_VIDEO];
        bad.extend_from_slice(&u32::MAX.to_be_bytes());
        let end = read_records(std::io::Cursor::new(bad), |_| ControlFlow::Continue(()));
        assert!(matches!(end, ReadEnd::Framing(FramingError::TooLarge(_))));
    }

    #[test]
    fn assembler_merges_config_and_waits_for_a_key_frame() {
        let mut a = AccessUnitAssembler::new();
        // P-frames before the first key frame are useless.
        assert_eq!(a.push(packet(1, false, false, b"p0")), None);
        assert_eq!(a.push(packet(2, true, false, b"SPSPPS")), None);
        let out = a.push(packet(3, false, true, b"IDR")).unwrap();
        assert_eq!(out.data, b"SPSPPSIDR");
        assert_eq!(out.pts_us, 3);
        assert!(out.key && !out.config);
        let out = a.push(packet(4, false, false, b"p1")).unwrap();
        assert_eq!(out.data, b"p1");
        // Later key frames get the parameter sets again.
        let out = a.push(packet(5, false, true, b"IDR2")).unwrap();
        assert_eq!(out.data, b"SPSPPSIDR2");
        // A new decoder: wait for a key frame, keep the parameter sets.
        a.restart();
        assert_eq!(a.push(packet(51, false, false, b"p2")), None);
        assert_eq!(
            a.push(packet(52, false, true, b"IDR2b")).unwrap().data,
            b"SPSPPSIDR2b"
        );
        // A new stream: reset, new config replaces the old one.
        a.reset();
        assert_eq!(a.push(packet(6, false, false, b"stale")), None);
        assert_eq!(a.push(packet(7, true, false, b"NEW")), None);
        assert_eq!(
            a.push(packet(8, false, true, b"IDR3")).unwrap().data,
            b"NEWIDR3"
        );
    }

    #[test]
    fn annexb_splitting() {
        let stream: Vec<u8> = [
            &[0, 0, 0, 1, 0x09, 0x10][..],    // AUD
            &[0, 0, 0, 1, 0x67, 1, 2, 3][..], // SPS
            &[0, 0, 0, 1, 0x68, 4][..],       // PPS
            &[0, 0, 1, 0x65, 5, 6, 7][..],    // IDR, 3-byte start code
            &[0, 0, 0, 1, 0x09, 0x30][..],    // AUD
            &[0, 0, 0, 1, 0x41, 8, 9][..],    // P slice
            &[0, 0, 0, 1, 0x09, 0x30][..],    // AUD
            &[0, 0, 0, 1, 0x41, 10][..],      // P slice
        ]
        .concat();
        let ranges = nal_ranges(&stream);
        assert_eq!(ranges.len(), 8);
        assert_eq!(nal_type(&stream[ranges[1].clone()]), 7);
        assert_eq!(nal_type(&stream[ranges[3].clone()]), 5);
        let units = split_access_units(&stream);
        assert_eq!(units.len(), 3);
        assert!(units[0].key);
        assert_eq!(
            units[0].config,
            [0, 0, 0, 1, 0x67, 1, 2, 3, 0, 0, 0, 1, 0x68, 4]
        );
        assert_eq!(units[0].frame, [0, 0, 1, 0x65, 5, 6, 7]);
        assert!(!units[1].key && units[1].config.is_empty());
        assert_eq!(units[2].frame, [0, 0, 0, 1, 0x41, 10]);
        assert!(split_access_units(&[]).is_empty());
    }

    #[cfg(feature = "mock")]
    #[test]
    fn embedded_clips_split_into_frames() {
        for (clip, frames) in [
            (crate::mirror::clips::PORTRAIT, 90),
            (crate::mirror::clips::LANDSCAPE, 90),
        ] {
            let units = split_access_units(clip);
            assert_eq!(units.len(), frames);
            assert!(units[0].key && !units[0].config.is_empty());
            assert_eq!(units.iter().filter(|u| u.key).count(), 3);
        }
    }
}
