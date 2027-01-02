// SPDX-License-Identifier: GPL-3.0-or-later
//! A fake phone for local development: announces itself as a phone, pairs
//! (auto-confirming the SAS unless `--manual`), then speaks every Milestone
//! 1 and 2 frame the desktop can ask for: battery and notifications, a fixed
//! set of SMS/MMS threads with an attachment, contacts as vCards, a media
//! session with album art, volumes, DND, connectivity, clipboard, file
//! offers (both directions, over secondary streams) and a small photo
//! gallery with thumbnails, originals and two-step deletion.
//!
//! ```text
//! cargo run -p tether-core --example fake_phone -- --port 7361 --name "Fake Phone"
//! cargo run -p tether-core --example fake_phone -- --dial 127.0.0.1:7360 --share-file /tmp/x.jpg
//! ```
//!
//! Pairing goes through `Core`, so code pairing is the commit-and-reveal
//! exchange of ADR-0020 (`PairRequest{commitment}`, `PairResponse`,
//! `PairReveal`) and the phone announces `pair.commit`. With `--no-cap
//! pair.commit` it looks like a version from before that: the desktop then
//! refuses to start code pairing with it (reason `upgrade`).
//!
//! Capabilities can be trimmed with `--no-cap messages --no-cap photos` to
//! test gating; `--m1` advertises only the Milestone 1 set; `--initiate`
//! makes the phone request pairing itself when it connects unpaired (tests
//! the desktop's pairing-request notification). While paired, text sent with
//! `tether-cli clipboard <id> send <word>` triggers test hooks: `share`
//! (offer the `--share-file`s again), `url`, `text` (share sheet), `clip`,
//! `call` (incoming call now), `hangup` (the caller hangs up; missed if
//! still ringing), `dnd-on` and `dnd-off` (do not disturb switched on the
//! phone).
//!
//! Calls (Milestone 3): `--call-in <secs>` rings with an incoming call that
//! many seconds after each (re)connect; unanswered calls end after 30 s as
//! missed (pushed as `CallLogChanged`). `CallCommand`s are honoured (answer,
//! reject, hang up, dial — the far end answers after 2 s —, mute, route,
//! silence), the call log holds ~50 entries and the phone sends its
//! `BtIdentity` (empty MAC, like Android) on connect.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tether_core::proto::v1::envelope::Msg;
use tether_core::proto::v1::{self as pb, StreamPurpose};
use tether_core::{
    Core, CoreConfig, DeviceKind, Event, ExpectedStream, OutgoingStream, Paths, PeerRequest,
    StreamSource, CAPABILITIES,
};

struct Args {
    port: u16,
    name: String,
    manual: bool,
    dial: Option<String>,
    data_dir: PathBuf,
    beacon: bool,
    no_caps: Vec<String>,
    m1: bool,
    share_files: Vec<PathBuf>,
    period: u64,
    initiate: bool,
    call_in: Option<u64>,
    mdns: bool,
}

fn parse_args() -> Args {
    let mut a = Args {
        port: 7361,
        name: "Fake Phone".into(),
        manual: false,
        dial: None,
        data_dir: std::env::temp_dir().join("tether-fake-phone"),
        beacon: true,
        no_caps: Vec::new(),
        m1: false,
        share_files: Vec::new(),
        period: 20,
        initiate: false,
        call_in: None,
        mdns: true,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--port" => a.port = it.next().and_then(|v| v.parse().ok()).unwrap_or(a.port),
            "--name" => a.name = it.next().unwrap_or(a.name),
            "--manual" => a.manual = true,
            "--dial" => a.dial = it.next(),
            "--data" => a.data_dir = it.next().map(PathBuf::from).unwrap_or(a.data_dir),
            "--no-beacon" => a.beacon = false,
            "--no-cap" => a.no_caps.extend(it.next()),
            "--m1" => a.m1 = true,
            "--share-file" => a.share_files.extend(it.next().map(PathBuf::from)),
            "--period" => a.period = it.next().and_then(|v| v.parse().ok()).unwrap_or(a.period),
            "--initiate" => a.initiate = true,
            "--no-mdns" => a.mdns = false,
            "--call-in" => a.call_in = it.next().and_then(|v| v.parse().ok()),
            _ => {
                eprintln!(
                    "usage: fake_phone [--port N] [--name S] [--manual] [--dial host:port] [--data DIR] \
                     [--no-beacon] [--no-cap CAP]... [--m1] [--share-file PATH]... [--period SECS] [--initiate] [--call-in SECS] [--no-mdns]"
                );
                std::process::exit(2);
            }
        }
    }
    a
}

/// Minimal valid PNG (stored deflate) so desktop notification servers can show it.
fn tiny_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    0xedb8_8320 ^ (crc >> 1)
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc32(&c).to_be_bytes());
    }
    let mut raw = Vec::with_capacity((h * (1 + 3 * w)) as usize);
    for _ in 0..h {
        raw.push(0u8); // filter byte: none
        raw.extend((0..w).flat_map(|_| rgb));
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    let mut z = vec![0x78, 0x01, 0x01];
    z.extend_from_slice(&(raw.len() as u16).to_le_bytes());
    z.extend_from_slice(&(!(raw.len() as u16)).to_le_bytes());
    z.extend_from_slice(&raw);
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

const ALICE: &str = "+1 555 010 2000";
const BOB: &str = "+15550103000";
const BANK: &str = "AX-BANK";

/// The fake phone's message store.
struct Store {
    messages: Vec<pb::Message>,
    next_id: u32,
    attachment_bytes: Vec<u8>,
    photos: Vec<(pb::MediaItem, Vec<u8>)>,
    pending_delete: Option<(String, Vec<String>)>,
    contacts_version: u64,
}

impl Store {
    fn new(now: u64, photo: Vec<u8>) -> Self {
        let mut s = Self {
            messages: Vec::new(),
            next_id: 1,
            attachment_bytes: photo.clone(),
            photos: Vec::new(),
            pending_delete: None,
            contacts_version: 1,
        };
        let day = 86_400_000u64;
        s.push(
            "1",
            ALICE,
            "Hey, are you coming tonight?",
            now - 3 * day,
            pb::MessageType::Inbox,
            true,
        );
        s.push(
            "1",
            ALICE,
            "Yes! Around 8.",
            now - 3 * day + 60_000,
            pb::MessageType::Sent,
            true,
        );
        s.push(
            "1",
            ALICE,
            "Perfect, see you then 🎉",
            now - 2 * day,
            pb::MessageType::Inbox,
            true,
        );
        let mut mms = s.push(
            "1",
            ALICE,
            "Look at this",
            now - day,
            pb::MessageType::Inbox,
            false,
        );
        mms.mms = true;
        mms.attachments.push(pb::Attachment {
            part_id: "part-100".into(),
            mime: "image/png".into(),
            size: photo.len() as u64,
            name: "IMG_0001.png".into(),
            width: 64,
            height: 64,
        });
        let last = s.messages.len() - 1;
        s.messages[last] = mms;
        s.push(
            "2",
            BOB,
            "Lunch tomorrow?",
            now - 5 * day,
            pb::MessageType::Inbox,
            true,
        );
        s.push(
            "2",
            BOB,
            "Sure, noon works",
            now - 5 * day + 300_000,
            pb::MessageType::Sent,
            true,
        );
        s.push(
            "3",
            BANK,
            "Your OTP is 482913. Do not share it.",
            now - 3_600_000,
            pb::MessageType::Inbox,
            false,
        );
        for i in 0..6u32 {
            let (w, h) = (640u32, 480u32);
            let bytes = tiny_png(8, 6, [(40 * i) as u8, 120, 200]);
            s.photos.push((
                pb::MediaItem {
                    id: format!("{}", 1000 + i),
                    name: format!("IMG_{:04}.png", 1000 + i),
                    mime: "image/png".into(),
                    date_ms: now - (i as u64) * 3_600_000,
                    size: bytes.len() as u64,
                    width: w,
                    height: h,
                    duration_ms: 0,
                    album: if i % 3 == 2 {
                        "Screenshots".into()
                    } else {
                        "Camera".into()
                    },
                    kind: if i % 3 == 2 {
                        pb::MediaKind::Screenshot as i32
                    } else {
                        pb::MediaKind::Image as i32
                    },
                    orientation: 0,
                },
                bytes,
            ));
        }
        s
    }

    fn push(
        &mut self,
        thread: &str,
        addr: &str,
        body: &str,
        date_ms: u64,
        t: pb::MessageType,
        read: bool,
    ) -> pb::Message {
        let m = pb::Message {
            id: format!("sms:{}", self.next_id),
            thread_id: thread.into(),
            addresses: vec![addr.into()],
            body: body.into(),
            date_ms,
            r#type: t as i32,
            read,
            sub_id: 1,
            attachments: vec![],
            mms: false,
            subject: String::new(),
        };
        self.next_id += 1;
        self.messages.push(m.clone());
        m
    }

    fn conversations(&self, since_ms: u64) -> Vec<pb::Conversation> {
        let mut by_thread: HashMap<String, Vec<&pb::Message>> = HashMap::new();
        for m in &self.messages {
            by_thread.entry(m.thread_id.clone()).or_default().push(m);
        }
        let mut out: Vec<pb::Conversation> = by_thread
            .into_iter()
            .filter_map(|(tid, msgs)| {
                let latest = msgs.iter().max_by_key(|m| m.date_ms)?;
                if latest.date_ms <= since_ms {
                    return None;
                }
                Some(pb::Conversation {
                    thread_id: tid,
                    addresses: latest.addresses.clone(),
                    snippet: latest.body.chars().take(80).collect(),
                    date_ms: latest.date_ms,
                    unread_count: msgs
                        .iter()
                        .filter(|m| !m.read && m.r#type == pb::MessageType::Inbox as i32)
                        .count() as u32,
                    message_count: msgs.len() as u32,
                    archived: false,
                    last_message_id: latest.id.clone(),
                })
            })
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.date_ms));
        out
    }

    fn page(&self, req: &pb::MessagesRequest) -> pb::Messages {
        let limit = if req.limit == 0 {
            200
        } else {
            req.limit.min(200)
        } as usize;
        let mut msgs: Vec<pb::Message> = self
            .messages
            .iter()
            .filter(|m| req.thread_id.is_empty() || m.thread_id == req.thread_id)
            .filter(|m| req.before_ms == 0 || m.date_ms < req.before_ms)
            .filter(|m| req.since_ms == 0 || m.date_ms >= req.since_ms)
            .cloned()
            .collect();
        msgs.sort_by_key(|a| std::cmp::Reverse(a.date_ms));
        let more = msgs.len() > limit;
        msgs.truncate(limit);
        pb::Messages {
            request_id: req.request_id.clone(),
            thread_id: req.thread_id.clone(),
            messages: msgs,
            more,
        }
    }

    fn vcards(&self) -> Vec<pb::ContactUpsert> {
        let photo = base64_encode(&self.attachment_bytes);
        vec![
            pb::ContactUpsert {
                uid: "c-alice".into(),
                version: self.contacts_version,
                vcard: format!(
                    "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Example;Alice;;;\r\nFN:Alice Example\r\nTEL;TYPE=CELL:{ALICE}\r\nEMAIL;TYPE=HOME:alice@example.org\r\nPHOTO;ENCODING=b;TYPE=PNG:{}\r\nX-TETHER-STARRED:1\r\nEND:VCARD\r\n",
                    fold(&photo)
                ),
            },
            pb::ContactUpsert {
                uid: "c-bob".into(),
                version: self.contacts_version,
                vcard: format!(
                    "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Builder;Bob;;;\r\nFN:Bob Builder\r\nTEL;TYPE=WORK:{BOB}\r\nEND:VCARD\r\n"
                ),
            },
        ]
    }
}

fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Fold a long vCard value at 72 columns (continuation lines start with a space).
fn fold(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && i % 72 == 0 {
            out.push_str("\r\n ");
        }
        out.push(ch);
    }
    out
}

fn media_session(playing: bool, art_hash: &str, counter: u32) -> pb::MediaSessions {
    pb::MediaSessions {
        sessions: vec![pb::MediaSession {
            id: "fake-player".into(),
            package: "org.fake.music".into(),
            app_name: "Fake Music".into(),
            title: format!("Track {}", counter % 5 + 1),
            artist: "The Fakes".into(),
            album: "Greatest Bits".into(),
            art_hash: art_hash.into(),
            playing,
            position_ms: 30_000,
            position_ts_ms: tether_core::now_ms(),
            duration_ms: 240_000,
            can_seek: true,
            can_next: true,
            can_prev: true,
            can_pause: true,
            can_play: true,
            playback_speed: 1.0,
        }],
    }
}

fn volumes(music: u32) -> pb::PhoneVolume {
    pb::PhoneVolume {
        streams: vec![
            pb::VolumeLevel {
                stream: pb::VolumeStream::Music as i32,
                level: music,
                max: 15,
                muted: music == 0,
            },
            pb::VolumeLevel {
                stream: pb::VolumeStream::Ring as i32,
                level: 10,
                max: 15,
                muted: false,
            },
            pb::VolumeLevel {
                stream: pb::VolumeStream::Notification as i32,
                level: 8,
                max: 15,
                muted: false,
            },
            pb::VolumeLevel {
                stream: pb::VolumeStream::Alarm as i32,
                level: 12,
                max: 15,
                muted: false,
            },
        ],
    }
}

fn connectivity() -> pb::Connectivity {
    pb::Connectivity {
        sims: vec![pb::SimInfo {
            sub_id: 1,
            carrier: "FakeTel".into(),
            network_type: "LTE".into(),
            level: 3,
            data_active: true,
            display_name: "SIM 1".into(),
        }],
        wifi_ssid: "FakeWifi".into(),
        wifi_level: 4,
        airplane_mode: false,
    }
}

/// Delayed things the fake phone does to itself.
enum Timer {
    /// Ring with a new incoming call.
    IncomingCall(String),
    /// The far end of an outgoing call picked up.
    DialAnswered(String, String),
    /// Nobody answered an incoming call.
    RingTimeout(String, String),
}

/// The fake phone's telephony: current calls and the call log.
struct Telephony {
    calls: Vec<pb::Call>,
    log: Vec<pb::CallLogEntry>,
    next_call: u32,
    next_log: u32,
    photo_hash: String,
}

impl Telephony {
    fn new(now: u64, photo_hash: String) -> Self {
        let people = [
            (ALICE, "Alice"),
            (BOB, "Bob"),
            ("+15550104000", ""),
            ("+441632960961", "Dentist"),
        ];
        let types = [
            pb::CallLogType::Incoming,
            pb::CallLogType::Outgoing,
            pb::CallLogType::Missed,
            pb::CallLogType::Outgoing,
            pb::CallLogType::Rejected,
            pb::CallLogType::Incoming,
        ];
        let mut log = Vec::new();
        for i in 0..50u32 {
            let (number, name) = people[(i as usize * 7 + 3) % people.len()];
            let t = types[i as usize % types.len()];
            log.push(pb::CallLogEntry {
                id: (100 + 50 - i).to_string(),
                number: number.into(),
                name: name.into(),
                r#type: t as i32,
                date_ms: now - (i as u64 + 1) * 3 * 3_600_000,
                duration_s: if matches!(t, pb::CallLogType::Missed | pb::CallLogType::Rejected) {
                    0
                } else {
                    30 + i * 17 % 600
                },
                sub_id: 1 + (i % 2) as i32,
                // Only the most recent missed call is unseen on the phone.
                new: t == pb::CallLogType::Missed && i < 6,
            });
        }
        Self {
            calls: Vec::new(),
            log,
            next_call: 1,
            next_log: 151,
            photo_hash,
        }
    }

    fn state(&self) -> pb::CallState {
        pb::CallState {
            calls: self.calls.clone(),
            can_control: true,
            can_dial: true,
        }
    }

    /// Push the state; ENDED calls go out once and are dropped.
    fn push(&mut self, core: &Core, id: &str) {
        let st = self.state();
        println!(
            "-> {} CallState: {}",
            &id[..8],
            st.calls
                .iter()
                .map(|c| format!(
                    "{}={:?}",
                    c.id,
                    pb::CallStatus::try_from(c.status).unwrap_or_default()
                ))
                .collect::<Vec<_>>()
                .join(", ")
        );
        if let Err(e) = core.send_call_state(id, st) {
            println!("   CallState not sent: {e}");
        }
        self.calls
            .retain(|c| c.status != pb::CallStatus::Ended as i32);
    }

    fn incoming(&mut self) -> pb::Call {
        let c = pb::Call {
            id: format!("call-{}", self.next_call),
            number: ALICE.into(),
            display_name: "Alice".into(),
            photo_hash: self.photo_hash.clone(),
            status: pb::CallStatus::Ringing as i32,
            direction: pb::CallDirection::Incoming as i32,
            start_ms: tether_core::now_ms(),
            sub_id: 1,
            route: pb::AudioRoute::Phone as i32,
            ..Default::default()
        };
        self.next_call += 1;
        self.calls.push(c.clone());
        c
    }

    fn dial(&mut self, number: &str, sub_id: i32) -> pb::Call {
        let c = pb::Call {
            id: format!("call-{}", self.next_call),
            number: number.into(),
            status: pb::CallStatus::Dialing as i32,
            direction: pb::CallDirection::Outgoing as i32,
            start_ms: tether_core::now_ms(),
            sub_id: if sub_id < 0 { 1 } else { sub_id },
            route: pb::AudioRoute::Phone as i32,
            ..Default::default()
        };
        self.next_call += 1;
        self.calls.push(c.clone());
        c
    }

    fn find(&mut self, call_id: &str) -> Option<&mut pb::Call> {
        self.calls.iter_mut().find(|c| c.id == call_id)
    }

    /// End a call and log it; returns the new log entry.
    fn end(&mut self, call_id: &str, kind: Option<pb::CallLogType>) -> Option<pb::CallLogEntry> {
        let c = self.find(call_id)?;
        if c.status == pb::CallStatus::Ended as i32 {
            return None;
        }
        let was_ringing = c.status == pb::CallStatus::Ringing as i32;
        c.status = pb::CallStatus::Ended as i32;
        let c = c.clone();
        let t = kind.unwrap_or(if c.direction == pb::CallDirection::Outgoing as i32 {
            pb::CallLogType::Outgoing
        } else if was_ringing {
            pb::CallLogType::Missed
        } else {
            pb::CallLogType::Incoming
        });
        let duration_s = if c.connected_ms > 0 {
            (tether_core::now_ms().saturating_sub(c.connected_ms) / 1000) as u32
        } else {
            0
        };
        let e = pb::CallLogEntry {
            id: self.next_log.to_string(),
            number: c.number.clone(),
            name: c.display_name.clone(),
            r#type: t as i32,
            date_ms: c.start_ms,
            duration_s,
            sub_id: c.sub_id,
            new: t == pb::CallLogType::Missed,
        };
        self.next_log += 1;
        self.log.insert(0, e.clone());
        Some(e)
    }

    /// `CallLogRequest`: newest first, `since_ms` and inclusive `before_ms`.
    fn page(&self, r: &pb::CallLogRequest) -> pb::CallLog {
        let limit = r.limit.clamp(1, 500) as usize;
        let all: Vec<&pb::CallLogEntry> = self
            .log
            .iter()
            .filter(|e| e.date_ms >= r.since_ms && (r.before_ms == 0 || e.date_ms <= r.before_ms))
            .collect();
        pb::CallLog {
            request_id: r.request_id.clone(),
            more: all.len() > limit,
            entries: all.into_iter().take(limit).cloned().collect(),
        }
    }
}

fn schedule(tx: &tokio::sync::mpsc::UnboundedSender<Timer>, after: Duration, t: Timer) {
    let tx = tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        let _ = tx.send(t);
    });
}

/// Handle a call-related request from the desktop.
fn handle_call_request(
    core: &Core,
    id: &str,
    request: PeerRequest,
    tel: &mut Telephony,
    timers: &tokio::sync::mpsc::UnboundedSender<Timer>,
    name: &str,
) {
    match request {
        PeerRequest::CallCommand(c) => {
            let action = pb::CallAction::try_from(c.action).unwrap_or_default();
            println!(
                "<- {} CallCommand {} {:?} call={:?} number={:?} sub={} on={} route={}",
                &id[..8],
                c.request_id,
                action,
                c.call_id,
                c.number,
                c.sub_id,
                c.on,
                c.route
            );
            let mut log_added = None;
            let (ok, error) = match action {
                pb::CallAction::Answer => match tel.find(&c.call_id) {
                    Some(call) if call.status == pb::CallStatus::Ringing as i32 => {
                        call.status = pb::CallStatus::Active as i32;
                        call.connected_ms = tether_core::now_ms();
                        (true, String::new())
                    }
                    _ => (false, "no ringing call with that id".to_string()),
                },
                pb::CallAction::Reject => {
                    let ringing = tel
                        .find(&c.call_id)
                        .is_some_and(|x| x.status == pb::CallStatus::Ringing as i32);
                    if ringing {
                        log_added = tel.end(&c.call_id, Some(pb::CallLogType::Rejected));
                        (true, String::new())
                    } else {
                        (false, "no ringing call with that id".to_string())
                    }
                }
                pb::CallAction::Hangup => match tel.end(&c.call_id, None) {
                    Some(e) => {
                        log_added = Some(e);
                        (true, String::new())
                    }
                    None => (false, "no such call".to_string()),
                },
                pb::CallAction::Dial => {
                    if c.number == "000" {
                        (false, "CALL_PHONE denied (test number 000)".to_string())
                    } else {
                        let call = tel.dial(&c.number, c.sub_id);
                        schedule(
                            timers,
                            Duration::from_secs(2),
                            Timer::DialAnswered(id.to_string(), call.id),
                        );
                        (true, String::new())
                    }
                }
                pb::CallAction::Mute => match tel.find(&c.call_id) {
                    Some(call) => {
                        call.muted = c.on;
                        (true, String::new())
                    }
                    None => (false, "no such call".to_string()),
                },
                pb::CallAction::Route => match tel.find(&c.call_id) {
                    Some(call) => {
                        call.route = c.route;
                        call.bt_device = if c.route == pb::AudioRoute::Bluetooth as i32 {
                            "Desktop".into()
                        } else {
                            String::new()
                        };
                        (true, String::new())
                    }
                    None => (false, "no such call".to_string()),
                },
                pb::CallAction::Silence => (true, String::new()),
                pb::CallAction::Unspecified => (false, "unknown action".to_string()),
            };
            if c.call_id == "never" {
                println!("   (not answering this command: timeout test)");
                return;
            }
            let _ = core.send(
                id,
                Msg::CallCommandResult(pb::CallCommandResult {
                    request_id: c.request_id,
                    ok,
                    error,
                }),
            );
            if ok && action != pb::CallAction::Silence {
                tel.push(core, id);
            }
            if let Some(e) = log_added {
                let _ = core.send(
                    id,
                    Msg::CallLogChanged(pb::CallLogChanged { added: vec![e] }),
                );
            }
        }
        PeerRequest::CallLog(r) => {
            let page = tel.page(&r);
            println!(
                "<- {} CallLogRequest {} since={} before={} limit={} -> {} entries more={}",
                &id[..8],
                r.request_id,
                r.since_ms,
                r.before_ms,
                r.limit,
                page.entries.len(),
                page.more
            );
            let _ = core.send(id, Msg::CallLog(page));
        }
        PeerRequest::Bt(r) => {
            let kind = pb::bt_request::Kind::try_from(r.kind).unwrap_or_default();
            println!(
                "<- {} BtRequest {kind:?} (a real phone would show Bluetooth guidance)",
                &id[..8]
            );
            let _ = core.send_bt_identity(
                id,
                pb::BtIdentity {
                    mac: String::new(),
                    name: name.to_string(),
                    enabled: true,
                    bonded_to_peer: false,
                    hfp_connected: false,
                },
            );
        }
        _ => {}
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args = parse_args();
    let mut cfg = CoreConfig::new(Paths::with_root(&args.data_dir), args.name.clone());
    cfg.kind = DeviceKind::Phone;
    cfg.port = args.port;
    cfg.beacon_port = if args.beacon {
        Some(tether_proto::DEFAULT_PORT)
    } else {
        None
    };
    cfg.assume_peer_port = Some(tether_proto::DEFAULT_PORT);
    cfg.enable_mdns = args.mdns;
    if args.m1 {
        cfg.capabilities = [
            // Not a Milestone 1 feature, but every current version pairs with
            // commit and reveal (ADR-0020); without it code pairing is refused.
            "pair.commit",
            "battery",
            "deviceinfo",
            "notifications",
            "notifications.reply",
            "blobs",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
    } else {
        cfg.capabilities = CAPABILITIES
            .iter()
            .filter(|c| !args.no_caps.iter().any(|n| n == *c))
            .map(|s| s.to_string())
            .collect();
    }
    let core = Core::start(cfg).await?;
    let mut rx = core.subscribe();
    println!(
        "fake phone {} id {} on port {} caps {:?}",
        args.name,
        core.self_id(),
        core.listen_port(),
        core.device(core.self_id())
            .map(|d| d.capabilities)
            .unwrap_or_default()
    );
    if let Some(addr) = &args.dial {
        core.add_manual_address(addr).await?;
    }

    let icon = tiny_png(48, 48, [0x3a, 0x86, 0xff]);
    let icon_hash = hex::encode(Sha256::digest(&icon));
    let art = tiny_png(64, 64, [0xe0, 0x40, 0x60]);
    let art_hash = hex::encode(Sha256::digest(&art));
    let photo = tiny_png(64, 64, [0x20, 0xc0, 0x80]);
    let mut store = Store::new(tether_core::now_ms(), photo);
    let mut counter = 0u32;
    let mut playing = true;
    let mut music_volume = 9u32;
    let mut dnd = pb::DndFilter::All;
    let mut share_counter = 0u32;
    let mut connected_up: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut pair_requested: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut redial_pending: std::collections::HashSet<String> = std::collections::HashSet::new();
    let dial_addr: Option<std::net::SocketAddr> = args.dial.as_deref().and_then(|a| a.parse().ok());
    let mut ticker = tokio::time::interval(Duration::from_secs(args.period.max(1)));
    ticker.tick().await;
    let incoming_dir = args.data_dir.join("incoming");
    let mut tel = Telephony::new(tether_core::now_ms(), icon_hash.clone());
    let (timer_tx, mut timer_rx) = tokio::sync::mpsc::unbounded_channel::<Timer>();

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            Some(t) = timer_rx.recv() => match t {
                Timer::IncomingCall(id) => {
                    if core.device(&id).is_some_and(|d| d.paired && d.connected) {
                        let c = tel.incoming();
                        println!("-> {} ringing: incoming call {} from Alice", &id[..8], c.id);
                        tel.push(&core, &id);
                        schedule(&timer_tx, Duration::from_secs(30), Timer::RingTimeout(id, c.id));
                    }
                }
                Timer::DialAnswered(id, call_id) => {
                    if let Some(c) = tel.find(&call_id).filter(|c| c.status == pb::CallStatus::Dialing as i32) {
                        c.status = pb::CallStatus::Active as i32;
                        c.connected_ms = tether_core::now_ms();
                        println!("-> {} outgoing call {call_id} answered by the far end", &id[..8]);
                        tel.push(&core, &id);
                    }
                }
                Timer::RingTimeout(id, call_id) => {
                    let ringing = tel.find(&call_id).is_some_and(|c| c.status == pb::CallStatus::Ringing as i32);
                    if ringing {
                        if let Some(e) = tel.end(&call_id, None) {
                            println!("-> {} call {call_id} not answered: missed", &id[..8]);
                            tel.push(&core, &id);
                            let _ = core.send(&id, Msg::CallLogChanged(pb::CallLogChanged { added: vec![e] }));
                        }
                    }
                }
            },
            _ = ticker.tick() => {
                for d in core.devices().into_iter().filter(|d| d.paired && d.connected) {
                    counter += 1;
                    let level = 100u32.saturating_sub(counter * 7 % 100);
                    let _ = core.send(&d.id, Msg::Battery(pb::Battery { level, charging: counter.is_multiple_of(4), low: level <= 15 }));
                    let _ = core.send(&d.id, Msg::NotificationPosted(pb::NotificationPosted {
                        key: format!("0|org.fake.chat|{counter}"),
                        package: "org.fake.chat".into(),
                        app_name: "Fake Chat".into(),
                        title: "Alice".into(),
                        text: format!("message number {counter}"),
                        when_ms: tether_core::now_ms(),
                        conversation: true,
                        clearable: true,
                        has_content_intent: true,
                        icon_hash: icon_hash.clone(),
                        actions: vec![
                            pb::NotificationAction { index: 0, title: "Reply".into(), remote_input: true, result_key: "text".into(), placeholder: "Reply to Alice".into() },
                            pb::NotificationAction { index: 1, title: "Mark read".into(), remote_input: false, result_key: String::new(), placeholder: String::new() },
                        ],
                        ..Default::default()
                    }));
                    // A new incoming SMS every other tick, pushed as MessageEvent.
                    if counter.is_multiple_of(2) {
                        let m = store.push("2", BOB, &format!("Ping #{counter} from the fake phone"), tether_core::now_ms(), pb::MessageType::Inbox, false);
                        let _ = core.send(&d.id, Msg::MessageEvent(pb::MessageEvent { message: Some(m), deleted: false }));
                    }
                    let _ = core.send(&d.id, Msg::MediaSessions(media_session(playing, &art_hash, counter)));
                    println!("-> {}: battery {level}% + notification #{counter}", d.name);
                }
            }
            ev = rx.recv() => {
                let Ok(ev) = ev else { break };
                match ev {
                    Event::DeviceAdded(id) => println!("device added {}", &id[..8]),
                    Event::DeviceChanged(id) => {
                        if let Some(d) = core.device(&id) {
                            println!("device {} {:?} paired={} connected={} reachable={} held={} state={}", &id[..8], d.name, d.paired, d.connected, d.reachable, d.held, d.pair_state);
                            // Test hooks below only concern the desktop we were told to dial, not
                            // other devices discovery may show (e.g. a real phone on the LAN).
                            let is_target = dial_addr.is_some_and(|a| d.addrs.contains(&a));
                            let up = d.paired && d.connected;
                            if up && !connected_up.contains(&id) {
                                // Like a real phone: push the snapshot on every (re)connect.
                                send_snapshot(&core, &id, playing, &art_hash, music_volume, dnd, counter);
                                let _ = core.send_bt_identity(&id, pb::BtIdentity {
                                    mac: String::new(),
                                    name: args.name.clone(),
                                    enabled: true,
                                    bonded_to_peer: false,
                                    hfp_connected: false,
                                });
                                if !tel.calls.is_empty() {
                                    tel.push(&core, &id);
                                }
                                if let Some(secs) = args.call_in {
                                    schedule(&timer_tx, Duration::from_secs(secs), Timer::IncomingCall(id.clone()));
                                }
                            }
                            if up { connected_up.insert(id.clone()); } else { connected_up.remove(&id); }
                            if args.initiate && is_target && !d.connected && !d.paired && !redial_pending.contains(&id) {
                                // An unpaired phone does not reconnect by itself; the user would tap
                                // the desktop in the app. Mimic that by redialling once.
                                if let Some(addr) = args.dial.clone() {
                                    redial_pending.insert(id.clone());
                                    let core2 = core.clone();
                                    tokio::spawn(async move {
                                        tokio::time::sleep(Duration::from_secs(1)).await;
                                        let _ = core2.add_manual_address(&addr).await;
                                    });
                                }
                            }
                            if d.connected {
                                redial_pending.remove(&id);
                            }
                            if args.initiate && is_target && d.connected && !d.paired && d.pair_state == tether_core::PairState::None && !pair_requested.contains(&id) {
                                pair_requested.insert(id.clone());
                                println!("-> requesting pairing with {}", &id[..8]);
                                let core2 = core.clone();
                                tokio::spawn(async move {
                                    tokio::time::sleep(Duration::from_millis(500)).await;
                                    if let Err(e) = core2.request_pair(&id).await { println!("   request_pair failed: {e}"); }
                                });
                            }
                        }
                    }
                    Event::PairingSasReady { device_id, sas, .. } => {
                        println!("SAS for {}: {}", &device_id[..8], sas);
                        if args.manual {
                            print!("confirm? [y/N] ");
                            std::io::stdout().flush()?;
                            let mut line = String::new();
                            std::io::stdin().read_line(&mut line)?;
                            if line.trim() == "y" { core.confirm_pair(&device_id)?; } else { core.reject_pair(&device_id)?; }
                        } else {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            println!("auto-confirming");
                            core.confirm_pair(&device_id)?;
                        }
                    }
                    Event::PairingFinished { device_id, success, reason } => {
                        println!("pairing with {} finished: success={success} {reason}", &device_id[..8]);
                        if success {
                            ticker.reset_immediately();
                            offer_share_files(&core, &device_id, &args.share_files, &mut share_counter);
                        } else {
                            pair_requested.remove(&device_id);
                        }
                    }
                    Event::PeerDisconnected { device_id, reason, .. } => {
                        println!("<- {} disconnected on purpose ({reason}); holding", &device_id[..8]);
                    }
                    Event::BlobRequested { device_id, hash } => {
                        let (data, mime) = if hash == icon_hash { (icon.clone(), "image/png") } else if hash == art_hash { (art.clone(), "image/png") } else { (Vec::new(), "") };
                        let _ = core.send(&device_id, Msg::Blob(pb::Blob { hash, mime: mime.into(), data: data.clone(), not_found: data.is_empty() }));
                    }
                    Event::NotificationActionRequested { device_id, key, index, reply_text } => {
                        println!("<- {} action on {key}: index {index} text {reply_text:?}", &device_id[..8]);
                        if index >= 0 {
                            let _ = core.send(&device_id, Msg::NotificationRemoved(pb::NotificationRemoved { key, reason: 1 }));
                        }
                    }
                    Event::NotificationDismissRequested { device_id, key } => {
                        println!("<- {} dismiss {key}", &device_id[..8]);
                        let _ = core.send(&device_id, Msg::NotificationRemoved(pb::NotificationRemoved { key, reason: 2 }));
                    }
                    Event::ClipboardReceived { device_id, clipboard } => {
                        println!("<- {} clipboard: {:?}", &device_id[..8], clipboard.text);
                        // Test hooks: "share" offers the --share-file set again, "url" shares a link.
                        match clipboard.text.trim() {
                            "share" => offer_share_files(&core, &device_id, &args.share_files, &mut share_counter),
                            "url" => {
                                let _ = core.send(&device_id, Msg::ShareText(pb::ShareText { text: String::new(), url: "https://example.org/".into(), open: true }));
                            }
                            "text" => {
                                let _ = core.send(&device_id, Msg::ShareText(pb::ShareText { text: "shared plain text".into(), url: String::new(), open: false }));
                            }
                            "clip" => {
                                let _ = core.send_clipboard(&device_id, "clipboard text from the fake phone");
                            }
                            "call" => {
                                let _ = timer_tx.send(Timer::IncomingCall(device_id.clone()));
                            }
                            // Do not disturb switched on the phone itself.
                            word @ ("dnd-on" | "dnd-off") => {
                                dnd = if word == "dnd-on" { pb::DndFilter::Priority } else { pb::DndFilter::All };
                                let _ = core.send(&device_id, Msg::DndState(pb::DndState { filter: dnd as i32, can_change: true }));
                            }
                            "hangup" => {
                                // The caller hangs up: missed if still ringing.
                                let ids: Vec<String> = tel.calls.iter().map(|c| c.id.clone()).collect();
                                let mut added = Vec::new();
                                for cid in ids {
                                    added.extend(tel.end(&cid, None));
                                }
                                tel.push(&core, &device_id);
                                if !added.is_empty() {
                                    let _ = core.send(&device_id, Msg::CallLogChanged(pb::CallLogChanged { added }));
                                }
                            }
                            _ => {}
                        }
                    }
                    Event::FileOffered { device_id, offer } => {
                        println!("<- {} offers {} file(s) as {}", &device_id[..8], offer.files.len(), offer.transfer_id);
                        for (i, f) in offer.files.iter().enumerate() {
                            core.expect_stream(&device_id, ExpectedStream {
                                ref_id: offer.transfer_id.clone(),
                                index: i as u32,
                                expected_size: f.size,
                                dest: incoming_dir.join(tether_core::streams::sanitize_name(&f.name)),
                            });
                        }
                        let _ = core.accept_files(&device_id, &offer.transfer_id, true, "");
                    }
                    Event::FileAccepted { device_id, accept } => {
                        println!("<- {} {} our offer {}", &device_id[..8], if accept.accepted { "accepted" } else { "rejected" }, accept.transfer_id);
                        if accept.accepted {
                            for (i, p) in args.share_files.iter().enumerate() {
                                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                let _ = core.send_stream(&device_id, OutgoingStream {
                                    purpose: StreamPurpose::File, ref_id: accept.transfer_id.clone(), index: i as u32,
                                    name, mime: "application/octet-stream".into(), source: StreamSource::File(p.clone()),
                                });
                            }
                        }
                    }
                    Event::StreamFinished { device_id, ref_id, index, direction, path, error } => {
                        println!("<- {} stream {ref_id}#{index} {direction:?} finished: path={path:?} error={error:?}", &device_id[..8]);
                    }
                    Event::StreamProgress { ref_id, index, bytes, total, .. } => {
                        println!("   stream {ref_id}#{index}: {bytes}/{total}");
                    }
                    Event::TransferCancelled { device_id, ref_id, reason, .. } => {
                        println!("<- {} cancelled {ref_id}: {reason}", &device_id[..8]);
                    }
                    Event::PeerRequest { device_id, request: request @ (PeerRequest::CallCommand(_) | PeerRequest::CallLog(_) | PeerRequest::Bt(_)) } => {
                        handle_call_request(&core, &device_id, request, &mut tel, &timer_tx, &args.name);
                    }
                    Event::BtIdentity { device_id, identity } => {
                        println!("<- {} BtIdentity mac={} name={:?} enabled={} bonded={} hfp={}", &device_id[..8], identity.mac, identity.name, identity.enabled, identity.bonded_to_peer, identity.hfp_connected);
                    }
                    Event::PeerRequest { device_id, request } => {
                        handle_request(&core, &device_id, request, &mut store, &mut playing, &mut music_volume, &mut dnd, &art_hash, counter, &incoming_dir).await;
                    }
                    other => println!("event: {other:?}"),
                }
            }
        }
    }
    core.shutdown();
    Ok(())
}

/// Offer the `--share-file` set to the desktop (phone → desktop transfer).
fn offer_share_files(core: &Core, id: &str, files: &[PathBuf], counter: &mut u32) {
    if files.is_empty() {
        return;
    }
    *counter += 1;
    let metas: Vec<pb::FileMeta> = files
        .iter()
        .filter_map(|p| {
            let meta = std::fs::metadata(p).ok()?;
            Some(pb::FileMeta {
                name: p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                size: meta.len(),
                mime: "application/octet-stream".into(),
                mtime_ms: 0,
            })
        })
        .collect();
    let tid = format!("share-{counter}");
    println!(
        "-> {} FileOffer {tid} with {} file(s)",
        &id[..8],
        metas.len()
    );
    if let Err(e) = core.offer_files(id, &tid, metas) {
        println!("   offer failed: {e}");
    }
}

/// Everything a real phone pushes right after `Hello` on a paired session.
fn send_snapshot(
    core: &Core,
    id: &str,
    playing: bool,
    art_hash: &str,
    music: u32,
    dnd: pb::DndFilter,
    counter: u32,
) {
    let _ = core.send(
        id,
        Msg::DeviceInfo(pb::DeviceInfo {
            model: "SM-F4K3".into(),
            manufacturer: "Fake".into(),
            os_version: "Android 14".into(),
            sdk_int: 34,
            phone_number: String::new(),
        }),
    );
    let _ = core.send(
        id,
        Msg::Battery(pb::Battery {
            level: 73,
            charging: false,
            low: false,
        }),
    );
    let _ = core.send(
        id,
        Msg::MediaSessions(media_session(playing, art_hash, counter)),
    );
    let _ = core.send(id, Msg::PhoneVolume(volumes(music)));
    let _ = core.send(
        id,
        Msg::DndState(pb::DndState {
            filter: dnd as i32,
            can_change: true,
        }),
    );
    let _ = core.send(id, Msg::Connectivity(connectivity()));
}

#[allow(clippy::too_many_arguments)]
async fn handle_request(
    core: &Core,
    id: &str,
    request: PeerRequest,
    store: &mut Store,
    playing: &mut bool,
    music: &mut u32,
    dnd: &mut pb::DndFilter,
    art_hash: &str,
    counter: u32,
    incoming_dir: &std::path::Path,
) {
    match request {
        PeerRequest::Conversations(r) => {
            let threads = store.conversations(r.since_ms);
            println!(
                "<- {} ConversationsRequest since {} -> {} threads",
                &id[..8],
                r.since_ms,
                threads.len()
            );
            let _ = core.send(
                id,
                Msg::ConversationList(pb::ConversationList {
                    threads,
                    complete: true,
                }),
            );
        }
        PeerRequest::Messages(r) => {
            let page = store.page(&r);
            println!(
                "<- {} MessagesRequest thread {:?} before {} since {} -> {} messages",
                &id[..8],
                r.thread_id,
                r.before_ms,
                r.since_ms,
                page.messages.len()
            );
            let _ = core.send(id, Msg::Messages(page));
        }
        PeerRequest::SendMessage(r) => {
            println!(
                "<- {} SendMessage {} to {:?}: {:?} ({} attachments)",
                &id[..8],
                r.request_id,
                r.addresses,
                r.body,
                r.attachments.len()
            );
            for (i, a) in r.attachments.iter().enumerate() {
                core.expect_stream(
                    id,
                    ExpectedStream {
                        ref_id: r.request_id.clone(),
                        index: i as u32,
                        expected_size: a.size,
                        dest: incoming_dir.join(format!(
                            "{}-{}",
                            r.request_id,
                            tether_core::streams::sanitize_name(&a.name)
                        )),
                    },
                );
            }
            let thread = if r.addresses.len() == 1
                && tether_core::streams::sanitize_name(&r.addresses[0])
                    == tether_core::streams::sanitize_name(ALICE)
            {
                "1"
            } else {
                "2"
            };
            let mut m = store.push(
                thread,
                r.addresses.first().map(String::as_str).unwrap_or(""),
                &r.body,
                tether_core::now_ms(),
                pb::MessageType::Sent,
                true,
            );
            m.addresses = r.addresses.clone();
            m.mms = !r.attachments.is_empty() || r.addresses.len() > 1;
            let core2 = core.clone();
            let id2 = id.to_string();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(800)).await;
                let _ = core2.send(
                    &id2,
                    Msg::SendMessageResult(pb::SendMessageResult {
                        request_id: r.request_id.clone(),
                        ok: true,
                        error: String::new(),
                        message_id: m.id.clone(),
                    }),
                );
                let _ = core2.send(
                    &id2,
                    Msg::MessageEvent(pb::MessageEvent {
                        message: Some(m),
                        deleted: false,
                    }),
                );
            });
        }
        PeerRequest::Attachment(r) => {
            println!(
                "<- {} AttachmentRequest {} for part {}",
                &id[..8],
                r.request_id,
                r.part_id
            );
            if r.part_id == "part-100" {
                let _ = core.send_stream(
                    id,
                    OutgoingStream {
                        purpose: StreamPurpose::Attachment,
                        ref_id: r.request_id,
                        index: 0,
                        name: "IMG_0001.png".into(),
                        mime: "image/png".into(),
                        source: StreamSource::Bytes(store.attachment_bytes.clone()),
                    },
                );
            } else {
                let _ = core.send(
                    id,
                    Msg::TransferCancel(pb::TransferCancel {
                        ref_id: r.request_id,
                        index: 0,
                        reason: "not_found".into(),
                    }),
                );
            }
        }
        PeerRequest::Contacts(r) => {
            let upserts: Vec<pb::ContactUpsert> = store
                .vcards()
                .into_iter()
                .filter(|u| {
                    !r.known
                        .iter()
                        .any(|k| k.uid == u.uid && k.version == u.version)
                })
                .collect();
            println!(
                "<- {} ContactsRequest ({} known) -> {} upserts",
                &id[..8],
                r.known.len(),
                upserts.len()
            );
            let _ = core.send(
                id,
                Msg::ContactsDelta(pb::ContactsDelta {
                    upserts,
                    deleted: vec![],
                    complete: true,
                }),
            );
        }
        PeerRequest::MediaCommand(c) => {
            println!(
                "<- {} MediaCommand {:?} pos {}",
                &id[..8],
                pb::MediaAction::try_from(c.action),
                c.position_ms
            );
            match pb::MediaAction::try_from(c.action) {
                Ok(pb::MediaAction::Play) => *playing = true,
                Ok(pb::MediaAction::Pause) | Ok(pb::MediaAction::Stop) => *playing = false,
                Ok(pb::MediaAction::Toggle) => *playing = !*playing,
                _ => {}
            }
            let _ = core.send(
                id,
                Msg::MediaSessions(media_session(
                    *playing,
                    art_hash,
                    counter
                        + u32::from(matches!(
                            pb::MediaAction::try_from(c.action),
                            Ok(pb::MediaAction::Next)
                        )),
                )),
            );
        }
        PeerRequest::SetVolume(v) => {
            println!(
                "<- {} SetPhoneVolume {:?} = {}",
                &id[..8],
                pb::VolumeStream::try_from(v.stream),
                v.level
            );
            if v.stream == pb::VolumeStream::Music as i32 {
                *music = v.level.min(15);
            }
            let _ = core.send(id, Msg::PhoneVolume(volumes(*music)));
        }
        PeerRequest::SetDnd(d) => {
            println!(
                "<- {} SetDnd {:?}",
                &id[..8],
                pb::DndFilter::try_from(d.filter)
            );
            if let Ok(f) = pb::DndFilter::try_from(d.filter) {
                *dnd = f;
            }
            let _ = core.send(
                id,
                Msg::DndState(pb::DndState {
                    filter: *dnd as i32,
                    can_change: true,
                }),
            );
        }
        PeerRequest::Ring(r) => println!(
            "<- {} RingPhone start={}  {}",
            &id[..8],
            r.start,
            if r.start { "RIIIING" } else { "silence" }
        ),
        PeerRequest::MediaQuery(q) => {
            let kind = pb::MediaKind::try_from(q.kind).unwrap_or(pb::MediaKind::All);
            let mut items: Vec<pb::MediaItem> = store
                .photos
                .iter()
                .map(|(i, _)| i.clone())
                .filter(|i| kind == pb::MediaKind::All || i.kind == kind as i32)
                .filter(|i| q.album.is_empty() || i.album == q.album)
                .filter(|i| q.before_ms == 0 || i.date_ms < q.before_ms)
                .collect();
            items.sort_by_key(|a| std::cmp::Reverse(a.date_ms));
            let limit = if q.limit == 0 { 500 } else { q.limit as usize };
            let more = items.len() > limit;
            items.truncate(limit);
            println!(
                "<- {} MediaQuery {:?} -> {} items",
                &id[..8],
                kind,
                items.len()
            );
            let _ = core.send(
                id,
                Msg::MediaItems(pb::MediaItems {
                    request_id: q.request_id,
                    items,
                    more,
                }),
            );
        }
        PeerRequest::Thumbnail(t) => {
            let found = store
                .photos
                .iter()
                .find(|(i, _)| i.id == t.id)
                .map(|(_, b)| b.clone());
            println!(
                "<- {} ThumbnailRequest {} @{} -> {}",
                &id[..8],
                t.id,
                t.max_px,
                if found.is_some() { "ok" } else { "not found" }
            );
            let _ = core.send(
                id,
                Msg::Thumbnail(pb::Thumbnail {
                    id: t.id,
                    max_px: t.max_px,
                    mime: "image/png".into(),
                    not_found: found.is_none(),
                    data: found.unwrap_or_default(),
                }),
            );
        }
        PeerRequest::MediaFetch(f) => {
            println!("<- {} MediaFetch {} for {}", &id[..8], f.request_id, f.id);
            match store.photos.iter().find(|(i, _)| i.id == f.id) {
                Some((item, bytes)) => {
                    let _ = core.send_stream(
                        id,
                        OutgoingStream {
                            purpose: StreamPurpose::Media,
                            ref_id: f.request_id,
                            index: 0,
                            name: item.name.clone(),
                            mime: item.mime.clone(),
                            source: StreamSource::Bytes(bytes.clone()),
                        },
                    );
                }
                None => {
                    let _ = core.send(
                        id,
                        Msg::TransferCancel(pb::TransferCancel {
                            ref_id: f.request_id,
                            index: 0,
                            reason: "not_found".into(),
                        }),
                    );
                }
            }
        }
        PeerRequest::CallCommand(_) | PeerRequest::CallLog(_) | PeerRequest::Bt(_) => {}
        PeerRequest::AppList => {
            println!("<- {} AppListRequest -> 2 apps", &id[..8]);
            let app = |package: &str, label: &str, system: bool| pb::AppInfo {
                package: package.into(),
                label: label.into(),
                icon_hash: String::new(),
                system,
                updated_ms: 0,
            };
            let _ = core.send_app_list(
                id,
                pb::AppList {
                    apps: vec![
                        app("com.android.settings", "Settings", true),
                        app("org.example.notes", "Notes", false),
                    ],
                },
            );
        }
        PeerRequest::AdbWifi(r) => {
            println!(
                "<- {} AdbWifiRequest enable={} (a real phone would switch Wireless debugging)",
                &id[..8],
                r.enable
            );
            let _ = core.send_adb_wifi_state(
                id,
                pb::AdbWifiState {
                    developer_options: true,
                    usb_debugging: true,
                    wireless_debugging: r.enable,
                    can_change: true,
                },
            );
        }
        PeerRequest::MediaDelete(d) => {
            println!(
                "<- {} MediaDelete {} {:?} (asking for confirmation first)",
                &id[..8],
                d.request_id,
                d.ids
            );
            let _ = core.send(
                id,
                Msg::MediaDeleteResult(pb::MediaDeleteResult {
                    request_id: d.request_id.clone(),
                    deleted: vec![],
                    failed: vec![],
                    needs_confirmation: true,
                }),
            );
            store.pending_delete = Some((d.request_id.clone(), d.ids.clone()));
            let (deleted, failed): (Vec<String>, Vec<String>) = d
                .ids
                .iter()
                .cloned()
                .partition(|i| store.photos.iter().any(|(p, _)| &p.id == i));
            store.photos.retain(|(p, _)| !deleted.contains(&p.id));
            let core2 = core.clone();
            let id2 = id.to_string();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let _ = core2.send(
                    &id2,
                    Msg::MediaDeleteResult(pb::MediaDeleteResult {
                        request_id: d.request_id,
                        deleted,
                        failed,
                        needs_confirmation: false,
                    }),
                );
                let _ = core2.send(&id2, Msg::MediaChanged(pb::MediaChanged {}));
            });
        }
    }
}
