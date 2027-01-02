// SPDX-License-Identifier: GPL-3.0-or-later
//! `a{sv}` builders for the Milestone 2 D-Bus shapes (docs/reference/dbus-api.md).

use std::collections::HashMap;

use tether_proto::v1::{self as pb};
use zbus::wire::{Array, Dict as WireDict, Signature, Structure};
use zbus::{OwnedVariant, Variant};

use super::dbus_text;

use crate::db::{ContactRow, MediaRow, MessageRow, ThreadRow};
use crate::features::files::Transfer;

/// Dictionary type used for every `a{sv}`.
pub type Dict = HashMap<String, OwnedVariant>;

/// Insert a value (silently skipping the rare conversion failure).
pub fn put<'a>(map: &mut Dict, key: &str, value: impl Into<Variant<'a>>) {
    if let Ok(v) = sanitize_variant(value.into()).and_then(OwnedVariant::try_from) {
        map.insert(dbus_text(key).into_owned(), v);
    }
}

/// D-Bus strings cannot contain NUL, even inside nested variants.
fn contains_nul(value: &Variant<'_>) -> bool {
    match value {
        Variant::Str(s) => s.as_str().contains('\0'),
        Variant::Variant(v) => contains_nul(v),
        Variant::Array(a) => {
            // Byte arrays are valid binary data and should not be expanded.
            a.element_signature() != &Signature::U8 && a.inner().iter().any(contains_nul)
        }
        Variant::Dict(d) => d.iter().any(|(k, v)| contains_nul(k) || contains_nul(v)),
        Variant::Structure(s) => s.fields().iter().any(contains_nul),
        _ => false,
    }
}

/// Preserve types and binary payloads; only replace NUL on the bus boundary.
pub(crate) fn sanitize_variant(value: Variant<'_>) -> zbus::Result<Variant<'_>> {
    if !contains_nul(&value) {
        return Ok(value);
    }
    Ok(match value {
        Variant::Str(s) => Variant::from(dbus_text(s.as_str()).into_owned()),
        Variant::Variant(v) => Variant::Variant(Box::new(sanitize_variant(*v)?)),
        Variant::Array(a) => {
            let mut out = Array::new(a.element_signature());
            for item in a.inner() {
                out.append(sanitize_variant(item.try_clone()?)?)?;
            }
            Variant::Array(out)
        }
        Variant::Dict(d) => {
            let Signature::Dict { key, value } = d.signature() else {
                return Ok(Variant::Dict(d));
            };
            let mut out = WireDict::new(key.signature(), value.signature());
            for (k, v) in d {
                out.append(sanitize_variant(k)?, sanitize_variant(v)?)?;
            }
            Variant::Dict(out)
        }
        Variant::Structure(s) => {
            let mut out = Structure::builder();
            for field in s.into_fields() {
                out.push_value(sanitize_variant(field)?);
            }
            Variant::Structure(out.build()?)
        }
        other => other,
    })
}

/// Conversation dict; `sub_id` is the SIM a reply goes out on by default
/// (-1 = the phone's default).
pub fn conversation_dict(t: &ThreadRow, display_name: &str, photo_path: &str, sub_id: i32) -> Dict {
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
    put(&mut m, "sub_id", sub_id);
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

/// `CallStatus` as the D-Bus string.
pub fn call_status_str(v: i32) -> &'static str {
    match pb::CallStatus::try_from(v) {
        Ok(pb::CallStatus::Ringing) => "ringing",
        Ok(pb::CallStatus::Dialing) => "dialing",
        Ok(pb::CallStatus::Active) => "active",
        Ok(pb::CallStatus::Holding) => "holding",
        Ok(pb::CallStatus::Ended) => "ended",
        _ => "ended",
    }
}

/// `AudioRoute` as the D-Bus string.
pub fn audio_route_str(v: i32) -> &'static str {
    match pb::AudioRoute::try_from(v) {
        Ok(pb::AudioRoute::Speaker) => "speaker",
        Ok(pb::AudioRoute::Bluetooth) => "bluetooth",
        _ => "phone",
    }
}

/// `CallLogType` as the D-Bus string.
pub fn call_log_type_str(v: i32) -> &'static str {
    match pb::CallLogType::try_from(v) {
        Ok(pb::CallLogType::Outgoing) => "outgoing",
        Ok(pb::CallLogType::Missed) => "missed",
        Ok(pb::CallLogType::Rejected) => "rejected",
        Ok(pb::CallLogType::Blocked) => "blocked",
        Ok(pb::CallLogType::Voicemail) => "voicemail",
        _ => "incoming",
    }
}

/// Call dict (docs/reference/dbus-api.md "Milestone 3 additions"); name and photo
/// resolved by the caller.
pub fn call_dict(c: &pb::Call, display_name: &str, photo_path: &str, audio_on_pc: bool) -> Dict {
    let mut m = Dict::new();
    put(&mut m, "id", c.id.clone());
    put(&mut m, "number", c.number.clone());
    put(&mut m, "display_name", display_name.to_string());
    put(&mut m, "photo_path", photo_path.to_string());
    put(&mut m, "status", call_status_str(c.status));
    let direction = if c.direction == pb::CallDirection::Outgoing as i32 {
        "outgoing"
    } else {
        "incoming"
    };
    put(&mut m, "direction", direction);
    put(&mut m, "start_ms", c.start_ms);
    put(&mut m, "connected_ms", c.connected_ms);
    put(&mut m, "sub_id", c.sub_id);
    put(&mut m, "muted", c.muted);
    put(&mut m, "route", audio_route_str(c.route));
    put(&mut m, "audio_on_pc", audio_on_pc);
    m
}

/// Call log dict; `name` is the resolved contact name (falls back to the
/// log's cached name).
pub fn call_log_dict(e: &pb::CallLogEntry, name: &str, photo_path: &str) -> Dict {
    let mut m = Dict::new();
    put(&mut m, "id", e.id.clone());
    put(&mut m, "number", e.number.clone());
    put(&mut m, "name", name.to_string());
    put(&mut m, "photo_path", photo_path.to_string());
    put(&mut m, "type", call_log_type_str(e.r#type));
    put(&mut m, "date_ms", e.date_ms);
    put(&mut m, "duration_s", e.duration_s);
    put(&mut m, "sub_id", e.sub_id);
    put(&mut m, "new", e.new);
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::AttachmentRow;
    use std::borrow::Cow;

    #[test]
    fn valid_text_is_borrowed_and_nul_is_replaced() {
        let valid = "hello 世界 שלום 🌍";
        assert!(matches!(dbus_text(valid), Cow::Borrowed(_)));
        assert_eq!(dbus_text(valid), valid);
        assert_eq!(dbus_text("\0hello\0world\0"), "�hello�world�");
    }

    #[test]
    fn nested_values_and_binary_data_keep_their_types() -> zbus::Result<()> {
        let mut nested = Dict::new();
        // Bypass put here to simulate an unsanitized nested variant.
        nested.insert(
            "key\0".into(),
            OwnedVariant::try_from(Variant::from(vec![(
                "one\0two".to_string(),
                7_u32,
                "three\0four".to_string(),
            )]))?,
        );
        let raw = Variant::from(vec![nested]);
        let expected_sig = raw.value_signature().clone();
        let clean = sanitize_variant(raw)?;
        assert_eq!(clean.value_signature(), &expected_sig);
        assert!(!contains_nul(&clean));
        let decoded: Vec<Dict> = OwnedVariant::try_from(clean)?.try_into()?;
        let tuple: Vec<(String, u32, String)> = decoded[0]["key�"].try_clone()?.try_into()?;
        assert_eq!(
            tuple,
            vec![("one�two".to_string(), 7, "three�four".to_string())]
        );

        let bytes = Variant::from(vec![0_u8, 1, 0, 255]);
        let clean = sanitize_variant(bytes.try_clone()?)?;
        assert_eq!(clean, bytes);
        Ok(())
    }

    #[test]
    fn conversation_and_message_keep_raw_source_data() -> zbus::Result<()> {
        let t = ThreadRow {
            thread_id: "synthetic".into(),
            addresses: vec!["addr\0ess".into()],
            snippet: "hello\0world".into(),
            date_ms: 42,
            message_count: 1,
            archived: false,
            last_message_id: "message".into(),
            unread_count: 1,
        };
        let m = MessageRow {
            id: "message".into(),
            thread_id: t.thread_id.clone(),
            addresses: t.addresses.clone(),
            body: t.snippet.clone(),
            date_ms: 42,
            kind: "inbox".into(),
            read: false,
            sub_id: 0,
            mms: true,
            subject: "sub\0ject".into(),
            pending: false,
            attachments: vec![AttachmentRow {
                part_id: "part".into(),
                message_id: "message".into(),
                mime: "text/plain".into(),
                size: 10,
                name: "file\0name".into(),
                width: 0,
                height: 0,
                path: "synthetic".into(),
            }],
        };
        let conv = conversation_dict(&t, "display\0name", "", 0);
        let msg = message_dict(&m, "sender\0name");
        assert!(!contains_nul(&Variant::from(vec![conv.clone()])));
        assert!(!contains_nul(&Variant::from(vec![msg.clone()])));
        assert_eq!(
            String::try_from(conv["snippet"].try_clone()?)?,
            "hello�world"
        );
        assert_eq!(String::try_from(msg["body"].try_clone()?)?, "hello�world");
        let addresses: Vec<String> = msg["addresses"].try_clone()?.try_into()?;
        assert_eq!(addresses, vec!["addr�ess"]);
        let attachments: Vec<Dict> = msg["attachments"].try_clone()?.try_into()?;
        assert_eq!(
            String::try_from(attachments[0]["name"].try_clone()?)?,
            "file�name"
        );
        assert_eq!(t.snippet, "hello\0world");
        assert_eq!(m.body, "hello\0world");
        assert_eq!(m.attachments[0].name, "file\0name");
        Ok(())
    }

    #[test]
    fn contact_and_media_fields_are_sanitized() -> zbus::Result<()> {
        let contact = ContactRow {
            display_name: "display\0name".into(),
            phones: vec![("type\0label".into(), "synthetic".into())],
            emails: vec![("type".into(), "mail\0address".into())],
            ..Default::default()
        };
        let dict = contact_dict(&contact);
        assert!(!contains_nul(&Variant::from(dict)));
        assert_eq!(contact.display_name, "display\0name");
        let media = pb::MediaSession {
            title: "track\0title".into(),
            artist: "ar\0tist".into(),
            ..Default::default()
        };
        let dict = media_session_dict(&media, "");
        assert_eq!(String::try_from(dict["title"].try_clone()?)?, "track�title");
        assert_eq!(media.title, "track\0title");
        Ok(())
    }

    #[test]
    fn notification_and_call_text_are_sanitized() {
        let notification = tether_core::Notification {
            posted: pb::NotificationPosted {
                title: "noti\0fication".into(),
                actions: vec![pb::NotificationAction {
                    title: "act\0ion".into(),
                    placeholder: "place\0holder".into(),
                    ..Default::default()
                }],
                messages: vec![pb::NotificationMessage {
                    sender: "sen\0der".into(),
                    text: "tex\0t".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            icon_path: None,
            app_icon_path: None,
        };
        let dict = super::super::device::notification_dict(&notification);
        assert!(!contains_nul(&Variant::from(dict)));
        assert_eq!(notification.posted.messages[0].text, "tex\0t");
        let call = pb::Call {
            number: "synthe\0tic".into(),
            ..Default::default()
        };
        let dict = call_dict(&call, "dis\0play", "", false);
        assert!(!contains_nul(&Variant::from(dict)));
        assert_eq!(call.number, "synthe\0tic");
    }

    // Same method and reply signature as Device1.GetConversations, using
    // synthetic rows rather than the real daemon or its message cache.
    struct SyntheticDevice;

    #[zbus::interface(name = "org.tether.Device1")]
    impl SyntheticDevice {
        #[zbus(property)]
        fn last_clipboard(&self) -> String {
            super::super::dbus_text("clip\0board").into_owned()
        }

        #[zbus(signal)]
        async fn clipboard_received(
            emitter: &zbus::object_server::SignalEmitter<'_>,
            text: String,
        ) -> zbus::Result<()>;

        fn get_conversations(&self, _limit: u32, _offset: u32) -> Vec<Dict> {
            vec![conversation_dict(
                &ThreadRow {
                    thread_id: "synthetic".into(),
                    addresses: vec!["synthetic".into()],
                    snippet: "hello\0world".into(),
                    date_ms: 42,
                    message_count: 1,
                    archived: false,
                    last_message_id: "message".into(),
                    unread_count: 0,
                },
                "synthetic",
                "",
                0,
            )]
        }
    }

    #[tokio::test]
    #[ignore = "requires an isolated session bus: dbus-run-session -- cargo test -p tetherd conversation_reply_on_session_bus -- --ignored"]
    async fn conversation_reply_on_session_bus() -> zbus::Result<()> {
        let service = zbus::connection::Builder::session()
            .name("org.tether.SyntheticTest")
            .serve_at("/org/tether/Devices/Synthetic", SyntheticDevice)
            .build()
            .await?;
        let client = zbus::Connection::session().await?;
        let proxy = zbus::Proxy::new(
            &client,
            "org.tether.SyntheticTest",
            "/org/tether/Devices/Synthetic",
            "org.tether.Device1",
        )
        .await?;
        for _ in 0..2 {
            let reply: Vec<Dict> = proxy.call("GetConversations", &(0_u32, 0_u32)).await?;
            assert_eq!(
                String::try_from(reply[0]["snippet"].try_clone()?)?,
                "hello�world"
            );
        }
        use super::super::BusSignalArg;
        use futures::StreamExt;
        let property: String = proxy.get_property("LastClipboard").await?;
        assert_eq!(property, "clip�board");
        let mut signals = proxy.receive_signal("ClipboardReceived").await?;
        let iface = service
            .object_server()
            .interface::<_, SyntheticDevice>("/org/tether/Devices/Synthetic")
            .await?;
        SyntheticDevice::clipboard_received(
            iface.signal_emitter(),
            "clip\0board".to_string().for_bus(),
        )
        .await?;
        let message = tokio::time::timeout(std::time::Duration::from_secs(2), signals.next())
            .await
            .map_err(|_| zbus::Error::Failure("clipboard signal timed out".into()))?
            .ok_or_else(|| zbus::Error::Failure("clipboard stream ended".into()))?;
        let text: String = message.body().deserialize()?;
        assert_eq!(text, "clip�board");
        drop(service);
        Ok(())
    }
}
