// SPDX-License-Identifier: GPL-3.0-or-later
//! `a{sv}` builders for the Milestone 2 D-Bus shapes (docs/dbus-api.md).

use std::collections::HashMap;

use tether_proto::v1::{self as pb};
use zbus::zvariant::{OwnedValue, Value};

use crate::db::{ContactRow, MediaRow, MessageRow, ThreadRow};
use crate::features::files::Transfer;

/// Dictionary type used for every `a{sv}`.
pub type Dict = HashMap<String, OwnedValue>;

/// Insert a value (silently skipping the rare conversion failure).
pub fn put<'a>(map: &mut Dict, key: &str, value: impl Into<Value<'a>>) {
    if let Ok(v) = OwnedValue::try_from(value.into()) {
        map.insert(key.to_string(), v);
    }
}

/// Conversation dict.
pub fn conversation_dict(t: &ThreadRow, display_name: &str, photo_path: &str) -> Dict {
    let mut m = Dict::new();
    put(&mut m, "thread_id", t.thread_id.clone());
    put(&mut m, "addresses", t.addresses.clone());
    put(&mut m, "display_name", display_name.to_string());
    put(&mut m, "snippet", t.snippet.clone());
    put(&mut m, "date_ms", t.date_ms);
    put(&mut m, "unread_count", t.unread_count);
    put(&mut m, "message_count", t.message_count);
    put(&mut m, "archived", t.archived);
    put(&mut m, "photo_path", photo_path.to_string());
    m
}

/// Message dict (`sender_name` resolved by the caller).
pub fn message_dict(msg: &MessageRow, sender_name: &str) -> Dict {
    let mut m = Dict::new();
    put(&mut m, "id", msg.id.clone());
    put(&mut m, "thread_id", msg.thread_id.clone());
    put(&mut m, "addresses", msg.addresses.clone());
    put(&mut m, "body", msg.body.clone());
    put(&mut m, "date_ms", msg.date_ms);
    put(&mut m, "type", msg.kind.clone());
    put(&mut m, "read", msg.read);
    put(&mut m, "sub_id", msg.sub_id);
    put(&mut m, "mms", msg.mms);
    put(&mut m, "subject", msg.subject.clone());
    let atts: Vec<Dict> = msg
        .attachments
        .iter()
        .map(|a| {
            let mut d = Dict::new();
            put(&mut d, "part_id", a.part_id.clone());
            put(&mut d, "mime", a.mime.clone());
            put(&mut d, "size", a.size);
            put(&mut d, "name", a.name.clone());
            put(&mut d, "width", a.width);
            put(&mut d, "height", a.height);
            put(&mut d, "path", a.path.clone());
            d
        })
        .collect();
    put(&mut m, "attachments", atts);
    put(&mut m, "sender_name", sender_name.to_string());
    put(&mut m, "pending", msg.pending);
    m
}

/// Contact dict.
pub fn contact_dict(c: &ContactRow) -> Dict {
    let mut m = Dict::new();
    put(&mut m, "uid", c.uid.clone());
    put(&mut m, "display_name", c.display_name.clone());
    put(&mut m, "phones", c.phones.clone());
    put(&mut m, "emails", c.emails.clone());
    put(&mut m, "photo_path", c.photo_path.clone());
    put(&mut m, "starred", c.starred);
    m
}

/// Media session dict.
pub fn media_session_dict(s: &pb::MediaSession, art_path: &str) -> Dict {
    let mut m = Dict::new();
    put(&mut m, "id", s.id.clone());
    put(&mut m, "package", s.package.clone());
    put(&mut m, "app_name", s.app_name.clone());
    put(&mut m, "title", s.title.clone());
    put(&mut m, "artist", s.artist.clone());
    put(&mut m, "album", s.album.clone());
    put(&mut m, "art_path", art_path.to_string());
    put(&mut m, "playing", s.playing);
    put(&mut m, "position_ms", s.position_ms);
    put(&mut m, "position_ts_ms", s.position_ts_ms);
    put(&mut m, "duration_ms", s.duration_ms);
    put(&mut m, "can_seek", s.can_seek);
    put(&mut m, "can_next", s.can_next);
    put(&mut m, "can_prev", s.can_prev);
    put(&mut m, "can_pause", s.can_pause);
    put(&mut m, "can_play", s.can_play);
    let speed = if s.playback_speed.is_finite() && s.playback_speed > 0.0 {
        f64::from(s.playback_speed)
    } else {
        1.0
    };
    put(&mut m, "playback_speed", speed);
    m
}

/// `(stream, level, max, muted)` tuples.
pub fn volume_tuples(v: &[pb::VolumeLevel]) -> Vec<(String, u32, u32, bool)> {
    v.iter()
        .map(|l| {
            (
                crate::features::media::volume_stream_str(l.stream).to_string(),
                l.level,
                l.max,
                l.muted,
            )
        })
        .collect()
}

/// Transfer dict.
pub fn transfer_dict(t: &Transfer) -> Dict {
    let mut m = Dict::new();
    put(&mut m, "transfer_id", t.transfer_id.clone());
    put(&mut m, "direction", t.direction.to_string());
    let files: Vec<Dict> = t
        .files
        .iter()
        .map(|f| {
            let mut d = Dict::new();
            put(&mut d, "name", f.name.clone());
            put(&mut d, "size", f.size);
            put(&mut d, "mime", f.mime.clone());
            put(&mut d, "bytes_done", f.bytes_done);
            put(&mut d, "path", f.path.clone());
            put(&mut d, "state", f.state.clone());
            d
        })
        .collect();
    put(&mut m, "files", files);
    put(&mut m, "bytes_done", t.bytes_done());
    put(&mut m, "bytes_total", t.bytes_total());
    put(&mut m, "state", t.state.clone());
    put(&mut m, "error", t.error.clone());
    put(&mut m, "started_ms", t.started_ms);
    m
}

/// Media item dict.
pub fn media_item_dict(r: &MediaRow) -> Dict {
    let mut m = Dict::new();
    put(&mut m, "id", r.id.clone());
    put(&mut m, "name", r.name.clone());
    put(&mut m, "mime", r.mime.clone());
    put(&mut m, "date_ms", r.date_ms);
    put(&mut m, "size", r.size);
    put(&mut m, "width", r.width);
    put(&mut m, "height", r.height);
    put(&mut m, "duration_ms", r.duration_ms);
    put(&mut m, "album", r.album.clone());
    put(&mut m, "kind", r.kind.clone());
    put(&mut m, "orientation", r.orientation);
    put(&mut m, "thumb_path", r.thumb_path.clone());
    m
}
