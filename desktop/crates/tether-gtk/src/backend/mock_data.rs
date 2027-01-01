// SPDX-License-Identifier: GPL-3.0-or-later
//! Fake data generators for [`super::mock::MockBackend`]: contacts, SMS/MMS
//! threads, a call log, a photo index and PNG rendering (thumbnails, originals, contact
//! photos, attachment images) via cairo → `GdkMemoryTexture` → PNG bytes.
//!
//! Everything is deterministic (xorshift PRNG with a fixed seed) so screenshots
//! and manual tests are reproducible between runs.

use std::path::{Path, PathBuf};

use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use tracing::warn;

use super::{
    Attachment, CallLogEntry, CallLogType, Contact, Conversation, MediaItem, Message, MessageType,
};

/// Tiny deterministic PRNG (xorshift64*).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in `0..n` (`n > 0`).
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next_u64() % n
        }
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }

    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

const FIRST_NAMES: &[&str] = &[
    "Ada",
    "Grace",
    "Linus",
    "Margaret",
    "Alan",
    "Dennis",
    "Barbara",
    "Ken",
    "Radia",
    "Tim",
    "Hedy",
    "Guido",
    "Anita",
    "Edsger",
    "Frances",
    "Donald",
    "Katherine",
    "Brian",
    "Sophie",
    "Niklaus",
    "Mary",
    "Bjarne",
    "Shafi",
    "Vint",
    "Lynn",
    "Yukihiro",
    "Adele",
    "Rob",
    "Karen",
    "Leslie",
    "Joan",
    "Jim",
    "Ida",
    "Carl",
    "Nadia",
    "Ole",
    "Mette",
    "Omar",
    "Priya",
    "Lukas",
];

const LAST_NAMES: &[&str] = &[
    "Lovelace",
    "Hopper",
    "Torvalds",
    "Hamilton",
    "Turing",
    "Ritchie",
    "Liskov",
    "Thompson",
    "Perlman",
    "Berners-Lee",
    "Lamarr",
    "van Rossum",
    "Borg",
    "Dijkstra",
    "Allen",
    "Knuth",
    "Johnson",
    "Kernighan",
    "Wilson",
    "Wirth",
    "Shaw",
    "Stroustrup",
    "Goldwasser",
    "Cerf",
    "Conway",
    "Matsumoto",
    "Goldberg",
    "Pike",
    "Jones",
    "Lamport",
    "Clarke",
    "Gray",
    "Rhodes",
    "Sassenrath",
    "Eghbal",
    "Hansen",
    "Nielsen",
    "Haddad",
    "Sharma",
    "Berg",
];

const INCOMING: &[&str] = &[
    "Hey, are you around?",
    "Did you see the pairing code? Mine says 754516.",
    "Running 10 minutes late, sorry!",
    "Can you send me the photos from Saturday?",
    "Lunch tomorrow? There's a new place near the station.",
    "Thanks for yesterday, that was fun 😄",
    "Your package has been delivered to the parcel locker.",
    "Call me when you have a minute.",
    "Did the deb install work on your machine?",
    "I'll bring the cables. Anything else?",
    "Movie night Friday? 🎬",
    "Reminder: dentist appointment at 14:30 tomorrow.",
    "The tablet wants to pair with the desktop again, is that you?",
    "Happy birthday!! 🎉🎂",
    "ok",
    "👍",
    "Can you pick up milk on the way home?",
    "Meeting moved to 11:00, room B2.",
    "Found the bug — the keystore digest must be NONE.",
    "Sending the file now, tell me when it arrives.",
];

const OUTGOING: &[&str] = &[
    "Yes, just got home.",
    "Same here, 754516 — confirming now.",
    "No problem, see you soon.",
    "Sure, sending them from the desktop in a sec.",
    "Sounds good, 12:30?",
    "Anytime!",
    "Great, I'll grab it tonight.",
    "On my way.",
    "Yes, works after a reboot.",
    "Maybe the HDMI adapter?",
    "I'm in 🍿",
    "Thanks for the reminder.",
    "Yep, that's me testing Tetheron.",
    "Thank you! 🙏",
    "👌",
    "Got it.",
    "Will do.",
    "Noted, thanks.",
    "Nice catch!",
    "Arrived, looks good.",
];

const ALBUMS: &[&str] = &[
    "Camera",
    "Screenshots",
    "WhatsApp Images",
    "Downloads",
    "Instagram",
];

/// Deterministic Danish-looking mobile number from an index.
fn phone_number(i: usize) -> String {
    let n = 20_00_00_00u64 + (i as u64 * 7_919) % 79_000_000;
    format!(
        "+45 {:02} {:02} {:02} {:02}",
        n / 1_000_000 % 100,
        n / 10_000 % 100,
        n / 100 % 100,
        n % 100
    )
}

/// Digits only, for address comparison.
pub fn normalize_address(a: &str) -> String {
    a.chars().filter(|c| c.is_ascii_digit()).collect()
}

/// Build `n` contacts; roughly every fifth has a generated photo under `dir`.
pub fn contacts(n: usize, dir: &Path, rng: &mut Rng) -> Vec<Contact> {
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let first = FIRST_NAMES[i % FIRST_NAMES.len()];
        let last = LAST_NAMES[(i * 7 + 3) % LAST_NAMES.len()];
        let display_name = format!("{first} {last}");
        let mut phones = vec![("mobile".to_owned(), phone_number(i))];
        if rng.chance(25) {
            phones.push(("home".to_owned(), phone_number(i + 1000)));
        }
        let emails = if rng.chance(60) {
            vec![(
                "home".to_owned(),
                format!(
                    "{}.{}@example.org",
                    first.to_lowercase(),
                    last.to_lowercase().replace([' ', '-'], "")
                ),
            )]
        } else {
            Vec::new()
        };
        let photo_path = if i % 5 == 0 {
            let path = dir.join(format!("contact-{i}.png"));
            let initials: String = display_name
                .split_whitespace()
                .filter_map(|w| w.chars().next())
                .take(2)
                .collect();
            if render_avatar(&path, &initials, (i as f64 * 47.0) % 360.0) {
                path.to_string_lossy().into_owned()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        out.push(Contact {
            uid: format!("contact-{i}"),
            display_name,
            phones,
            emails,
            photo_path,
            starred: i % 9 == 0,
        });
    }
    out.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    out
}

/// Build 20 threads with ~200 messages spread over the last 30 days. A few
/// messages carry image attachments (PNG rendered under `dir`) and one a PDF
/// chip without a cached path.
pub fn threads(
    contacts: &[Contact],
    dir: &Path,
    now_ms: u64,
    rng: &mut Rng,
) -> (Vec<Conversation>, Vec<Message>) {
    let mut conversations = Vec::new();
    let mut messages = Vec::new();
    let mut msg_seq = 1u64;
    let day = 86_400_000u64;

    for t in 0..20usize {
        let thread_id = format!("thread-{}", t + 1);
        // Threads 3 and 11 are groups, 17 and 19 are unknown numbers.
        let (addresses, display_name, photo_path): (Vec<String>, String, String) = match t {
            3 | 11 => {
                let members: Vec<&Contact> = (0..3)
                    .map(|k| &contacts[(t * 3 + k) % contacts.len()])
                    .collect();
                (
                    members.iter().map(|c| c.phones[0].1.clone()).collect(),
                    members
                        .iter()
                        .map(|c| {
                            c.display_name
                                .split(' ')
                                .next()
                                .unwrap_or_default()
                                .to_owned()
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                    members[0].photo_path.clone(),
                )
            }
            17 | 19 => (vec![phone_number(500 + t)], String::new(), String::new()),
            _ => {
                let c = &contacts[(t * 2) % contacts.len()];
                (
                    vec![c.phones[0].1.clone()],
                    c.display_name.clone(),
                    c.photo_path.clone(),
                )
            }
        };

        let count = if t < 4 { 18 } else { 6 + rng.below(8) as usize };
        // Newest thread first: thread t's latest message is ~t*0.7 days old.
        let latest = now_ms - (t as u64 * 7 * day / 10) - rng.below(3_600_000);
        let mut date = latest;
        let mut thread_msgs: Vec<Message> = Vec::with_capacity(count);
        for k in 0..count {
            let incoming = rng.chance(55);
            let body = if incoming {
                rng.pick(INCOMING).to_string()
            } else {
                rng.pick(OUTGOING).to_string()
            };
            let mut attachments = Vec::new();
            let mut mms = addresses.len() > 1;
            if t < 6 && k == 2 {
                // One image MMS per early thread (cached), rendered now.
                let path = dir.join(format!("att-{thread_id}-{k}.png"));
                let (w, h) = (640u32, 480u32);
                let cached = render_photo(&path, w, h, (t * 31 + k) as u64, "image");
                attachments.push(Attachment {
                    part_id: format!("part-{thread_id}-{k}"),
                    mime: "image/png".into(),
                    size: 48_000 + rng.below(90_000),
                    name: format!("IMG_{:04}.png", 1200 + t),
                    width: w,
                    height: h,
                    path: if cached {
                        path.to_string_lossy().into_owned()
                    } else {
                        String::new()
                    },
                });
                mms = true;
            } else if t == 1 && k == 5 {
                // Image that is not cached yet: the UI must call RequestAttachment.
                attachments.push(Attachment {
                    part_id: format!("part-{thread_id}-{k}"),
                    mime: "image/jpeg".into(),
                    size: 210_000,
                    name: "IMG_2231.jpg".into(),
                    width: 1024,
                    height: 768,
                    path: String::new(),
                });
                mms = true;
            } else if t == 2 && k == 7 {
                attachments.push(Attachment {
                    part_id: format!("part-{thread_id}-{k}"),
                    mime: "application/pdf".into(),
                    size: 1_340_000,
                    name: "invoice-2026-11.pdf".into(),
                    width: 0,
                    height: 0,
                    path: String::new(),
                });
                mms = true;
            }
            let sender_name = if incoming {
                if addresses.len() > 1 {
                    let idx = rng.below(addresses.len() as u64) as usize;
                    contacts
                        .iter()
                        .find(|c| c.phones.iter().any(|(_, n)| n == &addresses[idx]))
                        .map(|c| c.display_name.clone())
                        .unwrap_or_else(|| addresses[idx].clone())
                } else {
                    display_name.clone()
                }
            } else {
                String::new()
            };
            let kind = if incoming {
                MessageType::Inbox
            } else if t == 0 && k == 1 {
                MessageType::Failed
            } else {
                MessageType::Sent
            };
            thread_msgs.push(Message {
                id: format!("msg-{msg_seq}"),
                thread_id: thread_id.clone(),
                addresses: addresses.clone(),
                body: if attachments.is_empty() || rng.chance(50) {
                    body
                } else {
                    String::new()
                },
                date_ms: date,
                kind,
                read: !(t < 3 && incoming && k < 2),
                sub_id: if rng.chance(70) { 1 } else { 2 },
                mms,
                subject: String::new(),
                attachments,
                sender_name,
                pending: false,
            });
            msg_seq += 1;
            // Older messages: gaps between 2 minutes and a day and a half.
            date = date.saturating_sub(120_000 + rng.below(day + day / 2));
        }
        let unread = thread_msgs
            .iter()
            .filter(|m| !m.read && m.kind == MessageType::Inbox)
            .count() as u32;
        let newest = &thread_msgs[0];
        conversations.push(Conversation {
            thread_id: thread_id.clone(),
            addresses,
            display_name,
            snippet: snippet_for(newest),
            date_ms: newest.date_ms,
            unread_count: unread,
            message_count: thread_msgs.len() as u32,
            archived: false,
            photo_path,
            // A reply uses the SIM of the thread's newest message.
            reply_sim: Some(newest.sub_id).filter(|id| *id >= 0),
        });
        messages.extend(thread_msgs);
    }
    conversations.sort_by_key(|a| std::cmp::Reverse(a.date_ms));
    (conversations, messages)
}

/// Snippet text the daemon would compute for a thread's newest message.
pub fn snippet_for(m: &Message) -> String {
    let prefix = if m.kind.is_outgoing() { "You: " } else { "" };
    if m.body.is_empty() {
        if let Some(a) = m.attachments.first() {
            if a.is_image() {
                return format!("{prefix}📷 Photo");
            }
            return format!("{prefix}📎 {}", a.name);
        }
        return String::new();
    }
    format!("{prefix}{}", m.body)
}

/// Build the fake call log: `n` entries over the last ~100 days, newest
/// first, mostly contacts, a few unknown numbers, ~15 % missed (the newest
/// three unseen), some declined and one voicemail.
pub fn call_log(n: usize, contacts: &[Contact], now_ms: u64, rng: &mut Rng) -> Vec<CallLogEntry> {
    let mut out = Vec::with_capacity(n);
    let mut t = now_ms - 25 * 60_000;
    for i in 0..n {
        let (number, name, photo) = if contacts.is_empty() || rng.chance(15) {
            (
                format!(
                    "+45 {:02} {:02} {:02} {:02}",
                    20 + rng.below(70),
                    rng.below(100),
                    rng.below(100),
                    rng.below(100)
                ),
                String::new(),
                String::new(),
            )
        } else {
            // Favour the first dozen contacts like a real log would.
            let c = if rng.chance(60) {
                &contacts[rng.below(contacts.len().min(12) as u64) as usize]
            } else {
                rng.pick(contacts)
            };
            let number = c.phones.first().map(|(_, n)| n.clone()).unwrap_or_default();
            (number, c.display_name.clone(), c.photo_path.clone())
        };
        let roll = rng.below(100);
        let kind = match roll {
            0..=14 => CallLogType::Missed,
            15..=21 => CallLogType::Rejected,
            22..=55 => CallLogType::Outgoing,
            _ => CallLogType::Incoming,
        };
        let kind = if i == 17 {
            CallLogType::Voicemail
        } else if i == 40 {
            CallLogType::Blocked
        } else if i < 3 && i != 1 {
            // Two fresh missed calls at the top so the badge has something to show.
            CallLogType::Missed
        } else {
            kind
        };
        let duration_s = match kind {
            CallLogType::Incoming | CallLogType::Outgoing => 8 + rng.below(1_400) as u32,
            CallLogType::Voicemail => 31,
            _ => 0,
        };
        out.push(CallLogEntry {
            id: format!("log-{}", n - i),
            number,
            name,
            photo_path: photo,
            kind,
            date_ms: t,
            duration_s,
            sub_id: if rng.chance(80) { 1 } else { 2 },
            new: kind == CallLogType::Missed && i < 3,
        });
        // Calls cluster in the daytime: 20 min .. 2.5 days apart.
        t = t.saturating_sub(20 * 60_000 + rng.below(60 * 3_600_000));
    }
    out
}

/// Build the fake photo index: `n` items over the last 90 days, newest first.
pub fn media_items(n: usize, now_ms: u64, rng: &mut Rng) -> Vec<MediaItem> {
    let mut out = Vec::with_capacity(n);
    let span = 90u64 * 86_400_000;
    for i in 0..n {
        let roll = rng.below(100);
        let (kind, album, mime, ext) = if roll < 12 {
            ("video", "Camera", "video/mp4", "mp4")
        } else if roll < 25 {
            ("screenshot", "Screenshots", "image/png", "png")
        } else {
            let album = *rng.pick(&ALBUMS[2..]);
            if rng.chance(60) {
                ("image", "Camera", "image/jpeg", "jpg")
            } else {
                ("image", album, "image/jpeg", "jpg")
            }
        };
        let (width, height) = match kind {
            "screenshot" => (1080, 2340),
            "video" => (1920, 1080),
            _ => {
                if rng.chance(70) {
                    (4000, 3000)
                } else {
                    (3000, 4000)
                }
            }
        };
        let date_ms = now_ms - (i as u64 * span / n as u64) - rng.below(span / n as u64);
        let name = match kind {
            "screenshot" => format!(
                "Screenshot_2026{:02}{:02}-{:02}.{ext}",
                1 + i % 11,
                1 + i % 28,
                i % 60
            ),
            "video" => format!("VID_{:04}.{ext}", 7000 + i),
            _ => format!("IMG_{:04}.{ext}", 3000 + i),
        };
        out.push(MediaItem {
            id: format!("media-{}", i + 1),
            name,
            mime: mime.into(),
            date_ms,
            size: match kind {
                "video" => 18_000_000 + rng.below(90_000_000),
                "screenshot" => 300_000 + rng.below(900_000),
                _ => 2_000_000 + rng.below(5_000_000),
            },
            width,
            height,
            duration_ms: if kind == "video" {
                5_000 + rng.below(240_000)
            } else {
                0
            },
            album: album.into(),
            kind: kind.into(),
            orientation: 0,
            thumb_path: String::new(),
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// Render `paint(cr, w, h)` into a PNG at `path`. Returns `false` on failure.
pub fn render_png(
    path: &Path,
    w: u32,
    h: u32,
    paint: impl FnOnce(&cairo::Context, f64, f64),
) -> bool {
    let result = (|| -> Result<(), String> {
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32)
            .map_err(|e| e.to_string())?;
        {
            let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
            paint(&cr, f64::from(w), f64::from(h));
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().map_err(|e| e.to_string())?.to_vec();
        let bytes = glib::Bytes::from_owned(data);
        let texture = gdk::MemoryTexture::new(
            w as i32,
            h as i32,
            gdk::MemoryFormat::B8g8r8a8Premultiplied,
            &bytes,
            stride,
        );
        let png = texture.save_to_png_bytes();
        std::fs::write(path, png.as_ref()).map_err(|e| e.to_string())
    })();
    match result {
        Ok(()) => true,
        Err(e) => {
            warn!(path = %path.display(), "mock: cannot render PNG: {e}");
            false
        }
    }
}

fn hsl(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    (r + m, g + m, b + m)
}

/// A "photo": gradient background with translucent shapes; screenshots get a
/// phone-UI look; videos a dark letterboxed frame.
pub fn render_photo(path: &Path, w: u32, h: u32, seed: u64, kind: &str) -> bool {
    render_png(path, w, h, |cr, w, h| {
        let mut rng = Rng::new(
            seed.wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407),
        );
        let hue = rng.below(360) as f64;
        match kind {
            "screenshot" => {
                cr.set_source_rgb(0.96, 0.96, 0.98);
                let _ = cr.paint();
                // status bar
                cr.set_source_rgb(0.15, 0.15, 0.2);
                cr.rectangle(0.0, 0.0, w, h * 0.04);
                let _ = cr.fill();
                // cards
                let (r, g, b) = hsl(hue, 0.5, 0.55);
                for i in 0..5 {
                    let y = h * (0.08 + i as f64 * 0.17);
                    cr.set_source_rgba(r, g, b, if i == 0 { 1.0 } else { 0.18 });
                    rounded_rect(cr, w * 0.06, y, w * 0.88, h * 0.13, w * 0.03);
                    let _ = cr.fill();
                }
            }
            "video" => {
                cr.set_source_rgb(0.05, 0.05, 0.07);
                let _ = cr.paint();
                let (r, g, b) = hsl(hue, 0.6, 0.45);
                let grad = cairo::LinearGradient::new(0.0, h * 0.15, w, h * 0.85);
                grad.add_color_stop_rgb(0.0, r, g, b);
                let (r2, g2, b2) = hsl(hue + 60.0, 0.6, 0.35);
                grad.add_color_stop_rgb(1.0, r2, g2, b2);
                let _ = cr.set_source(&grad);
                cr.rectangle(0.0, h * 0.15, w, h * 0.7);
                let _ = cr.fill();
                for _ in 0..4 {
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
                    cr.arc(
                        rng.unit() * w,
                        h * 0.15 + rng.unit() * h * 0.7,
                        (0.05 + rng.unit() * 0.2) * w,
                        0.0,
                        std::f64::consts::TAU,
                    );
                    let _ = cr.fill();
                }
            }
            _ => {
                let (r, g, b) = hsl(hue, 0.55, 0.5);
                let (r2, g2, b2) = hsl(hue + 40.0 + rng.below(60) as f64, 0.6, 0.35);
                let grad = cairo::LinearGradient::new(0.0, 0.0, w, h);
                grad.add_color_stop_rgb(0.0, r, g, b);
                grad.add_color_stop_rgb(1.0, r2, g2, b2);
                let _ = cr.set_source(&grad);
                let _ = cr.paint();
                for i in 0..6 {
                    let (sr, sg, sb) = hsl(hue + 120.0 + i as f64 * 30.0, 0.6, 0.6);
                    cr.set_source_rgba(sr, sg, sb, 0.35);
                    if rng.chance(50) {
                        cr.arc(
                            rng.unit() * w,
                            rng.unit() * h,
                            (0.08 + rng.unit() * 0.25) * w.min(h),
                            0.0,
                            std::f64::consts::TAU,
                        );
                    } else {
                        let rw = (0.1 + rng.unit() * 0.4) * w;
                        let rh = (0.1 + rng.unit() * 0.4) * h;
                        rounded_rect(
                            cr,
                            rng.unit() * (w - rw),
                            rng.unit() * (h - rh),
                            rw,
                            rh,
                            12.0,
                        );
                    }
                    let _ = cr.fill();
                }
                // horizon
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.18);
                cr.rectangle(0.0, h * 0.72, w, h * 0.28);
                let _ = cr.fill();
            }
        }
    })
}

/// Circle avatar with initials.
pub fn render_avatar(path: &Path, initials: &str, hue: f64) -> bool {
    render_png(path, 192, 192, |cr, w, h| {
        let (r, g, b) = hsl(hue, 0.5, 0.5);
        let (r2, g2, b2) = hsl(hue + 30.0, 0.6, 0.35);
        let grad = cairo::LinearGradient::new(0.0, 0.0, w, h);
        grad.add_color_stop_rgb(0.0, r, g, b);
        grad.add_color_stop_rgb(1.0, r2, g2, b2);
        let _ = cr.set_source(&grad);
        cr.arc(w / 2.0, h / 2.0, w / 2.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
        cr.select_font_face(
            "Cantarell",
            cairo::FontSlant::Normal,
            cairo::FontWeight::Bold,
        );
        cr.set_font_size(h * 0.42);
        if let Ok(ext) = cr.text_extents(initials) {
            cr.move_to(
                w / 2.0 - ext.width() / 2.0 - ext.x_bearing(),
                h / 2.0 - ext.height() / 2.0 - ext.y_bearing(),
            );
            let _ = cr.show_text(initials);
        }
    })
}

/// Album art: dark square with a coloured disc.
pub fn render_album_art(path: &Path, seed: u64) -> bool {
    render_png(path, 512, 512, |cr, w, h| {
        let mut rng = Rng::new(seed);
        let hue = rng.below(360) as f64;
        let (r, g, b) = hsl(hue, 0.5, 0.18);
        cr.set_source_rgb(r, g, b);
        let _ = cr.paint();
        let (r, g, b) = hsl(hue + 180.0, 0.7, 0.55);
        cr.set_source_rgb(r, g, b);
        cr.arc(w * 0.5, h * 0.5, w * 0.33, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
        cr.arc(w * 0.5, h * 0.5, w * 0.08, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.25);
        cr.rectangle(0.0, h * 0.82, w, h * 0.18);
        let _ = cr.fill();
    })
}

/// A launcher icon: rounded square with the app's initial.
pub fn render_app_icon(path: &Path, initial: &str, hue: f64) -> bool {
    render_png(path, 128, 128, |cr, w, h| {
        let (r, g, b) = hsl(hue, 0.6, 0.52);
        let (r2, g2, b2) = hsl(hue + 25.0, 0.65, 0.38);
        let grad = cairo::LinearGradient::new(0.0, 0.0, w, h);
        grad.add_color_stop_rgb(0.0, r, g, b);
        grad.add_color_stop_rgb(1.0, r2, g2, b2);
        let _ = cr.set_source(&grad);
        rounded_rect(cr, 6.0, 6.0, w - 12.0, h - 12.0, 28.0);
        let _ = cr.fill();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
        cr.select_font_face(
            "Cantarell",
            cairo::FontSlant::Normal,
            cairo::FontWeight::Bold,
        );
        cr.set_font_size(h * 0.5);
        if let Ok(ext) = cr.text_extents(initial) {
            cr.move_to(
                w / 2.0 - ext.width() / 2.0 - ext.x_bearing(),
                h / 2.0 - ext.height() / 2.0 - ext.y_bearing(),
            );
            let _ = cr.show_text(initial);
        }
    })
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::PI;
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}

/// Scratch directory for generated files: `$TMPDIR/tether-mock-<pid>/`.
/// Stale directories from earlier runs are removed.
pub fn scratch_dir() -> PathBuf {
    let base = glib::tmp_dir();
    let own = format!("tether-mock-{}", std::process::id());
    if let Ok(entries) = std::fs::read_dir(&base) {
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            // Not our own: several backends in one process share it.
            if name.starts_with("tether-mock-") && name != own {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let dir = base.join(own);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        warn!(dir = %dir.display(), "mock: cannot create scratch dir: {e}");
    }
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic() {
        let mut a = Rng::new(7);
        let mut b = Rng::new(7);
        for _ in 0..10 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        for _ in 0..100 {
            assert!(a.below(10) < 10);
            let u = a.unit();
            assert!((0.0..1.0).contains(&u));
        }
    }

    #[test]
    fn generates_twenty_threads_with_messages() {
        let dir = std::env::temp_dir();
        let mut rng = Rng::new(1);
        let contacts = contacts(40, &dir, &mut rng);
        assert_eq!(contacts.len(), 40);
        let (convs, msgs) = threads(&contacts, &dir, 1_800_000_000_000, &mut rng);
        assert_eq!(convs.len(), 20);
        assert!(msgs.len() >= 150, "got {}", msgs.len());
        // Newest first.
        assert!(convs.windows(2).all(|w| w[0].date_ms >= w[1].date_ms));
        assert!(convs.iter().any(|c| c.is_group()));
        assert!(msgs.iter().any(|m| !m.attachments.is_empty()));
        assert_eq!(normalize_address("+45 12 34 56 78"), "4512345678");
    }

    #[test]
    fn generates_call_log() {
        let dir = std::env::temp_dir();
        let mut rng = Rng::new(5);
        let contacts = contacts(10, &dir, &mut rng);
        let log = call_log(80, &contacts, 1_800_000_000_000, &mut rng);
        assert_eq!(log.len(), 80);
        assert!(log.windows(2).all(|w| w[0].date_ms > w[1].date_ms));
        assert!(log.iter().filter(|e| e.kind == CallLogType::Missed).count() >= 3);
        assert_eq!(log.iter().filter(|e| e.new).count(), 2);
        let ids: std::collections::HashSet<&str> = log.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids.len(), 80);
    }

    #[test]
    fn generates_media_index() {
        let mut rng = Rng::new(3);
        let items = media_items(300, 1_800_000_000_000, &mut rng);
        assert_eq!(items.len(), 300);
        assert!(items.windows(2).all(|w| w[0].date_ms >= w[1].date_ms));
        assert!(items.iter().any(|i| i.is_video() && i.duration_ms > 0));
        assert!(items.iter().any(|i| i.kind == "screenshot"));
    }

    #[test]
    fn renders_png() {
        let path =
            std::env::temp_dir().join(format!("tether-mock-test-{}.png", std::process::id()));
        assert!(render_photo(&path, 64, 48, 42, "image"));
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let _ = std::fs::remove_file(path);
    }
}
