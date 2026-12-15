// SPDX-License-Identifier: GPL-3.0-or-later
//! Core-level round trips of the Milestone 2 feature frames between two
//! in-process cores, including capability gating.

mod common;

use tether_core::proto::v1::envelope::Msg;
use tether_core::proto::v1::{self as pb, StreamPurpose};
use tether_core::{
    DeviceKind, Error, Event, ExpectedStream, OutgoingStream, PeerRequest, StreamDirection,
    StreamSource,
};

use common::*;

#[tokio::test]
async fn messages_and_attachments_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    // Conversations
    desk.request_conversations(phone.self_id(), 0).unwrap();
    match wait_for(&mut ep, "conv req", |e| {
        matches!(
            e,
            Event::PeerRequest {
                request: PeerRequest::Conversations(_),
                ..
            }
        )
    })
    .await
    {
        Event::PeerRequest {
            request: PeerRequest::Conversations(r),
            ..
        } => assert_eq!(r.since_ms, 0),
        _ => unreachable!(),
    }
    phone
        .send(
            desk.self_id(),
            Msg::ConversationList(pb::ConversationList {
                threads: vec![pb::Conversation {
                    thread_id: "7".into(),
                    addresses: vec!["+15551234567".into()],
                    snippet: "hi".into(),
                    date_ms: 1000,
                    unread_count: 1,
                    message_count: 2,
                    archived: false,
                    last_message_id: "sms:2".into(),
                }],
                complete: true,
            }),
        )
        .unwrap();
    match wait_for(&mut ed, "conv list", |e| {
        matches!(e, Event::ConversationList { .. })
    })
    .await
    {
        Event::ConversationList { list, .. } => {
            assert_eq!(list.threads.len(), 1);
            assert_eq!(list.threads[0].thread_id, "7");
        }
        _ => unreachable!(),
    }

    // Messages page
    desk.request_messages(
        phone.self_id(),
        pb::MessagesRequest {
            request_id: "r1".into(),
            thread_id: "7".into(),
            before_ms: 0,
            since_ms: 0,
            limit: 200,
        },
    )
    .unwrap();
    wait_for(&mut ep, "msg req", |e| {
        matches!(e, Event::PeerRequest { request: PeerRequest::Messages(r), .. } if r.request_id == "r1")
    })
    .await;
    phone
        .send(
            desk.self_id(),
            Msg::Messages(pb::Messages {
                request_id: "r1".into(),
                thread_id: "7".into(),
                messages: vec![pb::Message {
                    id: "sms:2".into(),
                    thread_id: "7".into(),
                    addresses: vec!["+15551234567".into()],
                    body: "hi".into(),
                    date_ms: 1000,
                    r#type: pb::MessageType::Inbox as i32,
                    read: false,
                    sub_id: 1,
                    attachments: vec![],
                    mms: false,
                    subject: String::new(),
                }],
                more: false,
            }),
        )
        .unwrap();
    match wait_for(&mut ed, "messages", |e| matches!(e, Event::Messages { .. })).await {
        Event::Messages { messages, .. } => assert_eq!(messages.messages[0].body, "hi"),
        _ => unreachable!(),
    }

    // SendMessage with one attachment stream; phone answers with a result.
    desk.send_message(
        phone.self_id(),
        pb::SendMessage {
            request_id: "s1".into(),
            addresses: vec!["+15551234567".into()],
            body: "photo".into(),
            sub_id: -1,
            attachments: vec![pb::OutgoingAttachment {
                name: "a.jpg".into(),
                mime: "image/jpeg".into(),
                size: 4,
            }],
        },
    )
    .unwrap();
    desk.send_stream(
        phone.self_id(),
        OutgoingStream {
            purpose: StreamPurpose::Attachment,
            ref_id: "s1".into(),
            index: 0,
            name: "a.jpg".into(),
            mime: "image/jpeg".into(),
            source: StreamSource::Bytes(b"JPEG".to_vec()),
        },
    )
    .unwrap();
    match wait_for(&mut ep, "send req", |e| {
        matches!(
            e,
            Event::PeerRequest {
                request: PeerRequest::SendMessage(_),
                ..
            }
        )
    })
    .await
    {
        Event::PeerRequest {
            request: PeerRequest::SendMessage(r),
            ..
        } => {
            assert_eq!(r.attachments.len(), 1);
            phone.expect_stream(
                desk.self_id(),
                ExpectedStream {
                    ref_id: r.request_id.clone(),
                    index: 0,
                    expected_size: r.attachments[0].size,
                    dest: tmp.path().join("phone-att").join("a.jpg"),
                },
            );
        }
        _ => unreachable!(),
    }
    match wait_for(&mut ep, "attachment", |e| {
        matches!(
            e,
            Event::StreamFinished {
                direction: StreamDirection::In,
                ..
            }
        )
    })
    .await
    {
        Event::StreamFinished { path, error, .. } => {
            assert!(error.is_none(), "{error:?}");
            assert_eq!(std::fs::read(path.unwrap()).unwrap(), b"JPEG");
        }
        _ => unreachable!(),
    }
    phone
        .send(
            desk.self_id(),
            Msg::SendMessageResult(pb::SendMessageResult {
                request_id: "s1".into(),
                ok: true,
                error: String::new(),
                message_id: "mms:9".into(),
            }),
        )
        .unwrap();
    match wait_for(&mut ed, "result", |e| {
        matches!(e, Event::SendMessageResult { .. })
    })
    .await
    {
        Event::SendMessageResult { result, .. } => {
            assert!(result.ok);
            assert_eq!(result.message_id, "mms:9");
        }
        _ => unreachable!(),
    }

    // AttachmentRequest answered with a stream.
    desk.request_attachment(phone.self_id(), "a1", "part-5")
        .unwrap();
    desk.expect_stream(
        phone.self_id(),
        ExpectedStream {
            ref_id: "a1".into(),
            index: 0,
            expected_size: 0,
            dest: tmp.path().join("desk-att").join("part-5.jpg"),
        },
    );
    wait_for(&mut ep, "att req", |e| {
        matches!(e, Event::PeerRequest { request: PeerRequest::Attachment(r), .. } if r.part_id == "part-5")
    })
    .await;
    phone
        .send_stream(
            desk.self_id(),
            OutgoingStream {
                purpose: StreamPurpose::Attachment,
                ref_id: "a1".into(),
                index: 0,
                name: "IMG.jpg".into(),
                mime: "image/jpeg".into(),
                source: StreamSource::Bytes(vec![0xff, 0xd8]),
            },
        )
        .unwrap();
    match wait_for(&mut ed, "att in", |e| {
        matches!(
            e,
            Event::StreamFinished {
                direction: StreamDirection::In,
                ..
            }
        )
    })
    .await
    {
        Event::StreamFinished { path, error, .. } => {
            assert!(error.is_none(), "{error:?}");
            assert_eq!(std::fs::read(path.unwrap()).unwrap(), vec![0xff, 0xd8]);
        }
        _ => unreachable!(),
    }

    // Live push.
    phone
        .send(
            desk.self_id(),
            Msg::MessageEvent(pb::MessageEvent {
                message: Some(pb::Message {
                    id: "sms:3".into(),
                    thread_id: "7".into(),
                    body: "new".into(),
                    date_ms: 2000,
                    r#type: pb::MessageType::Inbox as i32,
                    ..Default::default()
                }),
                deleted: false,
            }),
        )
        .unwrap();
    wait_for(&mut ed, "event", |e| {
        matches!(e, Event::MessageEvent { event, .. } if event.message.as_ref().is_some_and(|m| m.id == "sms:3"))
    })
    .await;
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn contacts_clipboard_files_photos_misc_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    desk.request_contacts(
        phone.self_id(),
        vec![pb::KnownContact {
            uid: "u1".into(),
            version: 5,
        }],
    )
    .unwrap();
    match wait_for(&mut ep, "contacts req", |e| {
        matches!(
            e,
            Event::PeerRequest {
                request: PeerRequest::Contacts(_),
                ..
            }
        )
    })
    .await
    {
        Event::PeerRequest {
            request: PeerRequest::Contacts(r),
            ..
        } => assert_eq!(r.known[0].uid, "u1"),
        _ => unreachable!(),
    }
    phone
        .send(
            desk.self_id(),
            Msg::ContactsDelta(pb::ContactsDelta {
                upserts: vec![pb::ContactUpsert {
                    uid: "u2".into(),
                    version: 1,
                    vcard: "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Alice\r\nEND:VCARD\r\n".into(),
                }],
                deleted: vec!["u1".into()],
                complete: true,
            }),
        )
        .unwrap();
    match wait_for(&mut ed, "delta", |e| {
        matches!(e, Event::ContactsDelta { .. })
    })
    .await
    {
        Event::ContactsDelta { delta, .. } => {
            assert_eq!(delta.deleted, vec!["u1".to_string()]);
            assert!(delta.complete);
        }
        _ => unreachable!(),
    }
    phone
        .send(desk.self_id(), Msg::ContactsChanged(pb::ContactsChanged {}))
        .unwrap();
    wait_for(&mut ed, "changed", |e| {
        matches!(e, Event::ContactsChanged { .. })
    })
    .await;

    // Clipboard both ways.
    desk.send_clipboard(phone.self_id(), "from desk").unwrap();
    match wait_for(&mut ep, "clip", |e| {
        matches!(e, Event::ClipboardReceived { .. })
    })
    .await
    {
        Event::ClipboardReceived { clipboard, .. } => assert_eq!(clipboard.text, "from desk"),
        _ => unreachable!(),
    }
    phone.send_clipboard(desk.self_id(), "from phone").unwrap();
    wait_for(&mut ed, "clip", |e| {
        matches!(e, Event::ClipboardReceived { clipboard, .. } if clipboard.text == "from phone")
    })
    .await;
    assert!(matches!(
        desk.send_clipboard(phone.self_id(), &"x".repeat(1024 * 1024 + 1)),
        Err(Error::Protocol(_))
    ));

    // Share, DND, volume, media, connectivity pushes.
    phone
        .send(
            desk.self_id(),
            Msg::ShareText(pb::ShareText {
                text: String::new(),
                url: "https://example.org".into(),
                open: true,
            }),
        )
        .unwrap();
    wait_for(&mut ed, "share", |e| {
        matches!(e, Event::ShareReceived { share, .. } if share.open && share.url == "https://example.org")
    })
    .await;
    desk.set_dnd(phone.self_id(), pb::DndFilter::Priority)
        .unwrap();
    wait_for(&mut ep, "set dnd", |e| {
        matches!(e, Event::PeerRequest { request: PeerRequest::SetDnd(d), .. } if d.filter == pb::DndFilter::Priority as i32)
    })
    .await;
    desk.ring_phone(phone.self_id(), true).unwrap();
    wait_for(
        &mut ep,
        "ring",
        |e| matches!(e, Event::PeerRequest { request: PeerRequest::Ring(r), .. } if r.start),
    )
    .await;
    desk.set_phone_volume(phone.self_id(), pb::VolumeStream::Music, 7)
        .unwrap();
    wait_for(&mut ep, "vol", |e| {
        matches!(e, Event::PeerRequest { request: PeerRequest::SetVolume(v), .. } if v.level == 7)
    })
    .await;
    desk.media_command(phone.self_id(), "sess", pb::MediaAction::Seek, 1234)
        .unwrap();
    wait_for(&mut ep, "media cmd", |e| {
        matches!(e, Event::PeerRequest { request: PeerRequest::MediaCommand(c), .. } if c.position_ms == 1234)
    })
    .await;
    phone
        .send(
            desk.self_id(),
            Msg::MediaSessions(pb::MediaSessions {
                sessions: vec![pb::MediaSession {
                    id: "sess".into(),
                    title: "Song".into(),
                    playing: true,
                    ..Default::default()
                }],
            }),
        )
        .unwrap();
    wait_for(&mut ed, "sessions", |e| {
        matches!(e, Event::MediaSessions { sessions, .. } if sessions.sessions[0].title == "Song")
    })
    .await;
    phone
        .send(
            desk.self_id(),
            Msg::Connectivity(pb::Connectivity {
                wifi_ssid: "Home".into(),
                wifi_level: 3,
                ..Default::default()
            }),
        )
        .unwrap();
    wait_for(
        &mut ed,
        "conn",
        |e| matches!(e, Event::Connectivity { info, .. } if info.wifi_ssid == "Home"),
    )
    .await;

    // Files: offer / accept and streams.
    desk.offer_files(
        phone.self_id(),
        "f1",
        vec![pb::FileMeta {
            name: "doc.pdf".into(),
            size: 3,
            mime: "application/pdf".into(),
            mtime_ms: 0,
        }],
    )
    .unwrap();
    match wait_for(&mut ep, "offer", |e| matches!(e, Event::FileOffered { .. })).await {
        Event::FileOffered { offer, .. } => {
            assert_eq!(offer.transfer_id, "f1");
            phone.expect_stream(
                desk.self_id(),
                ExpectedStream {
                    ref_id: "f1".into(),
                    index: 0,
                    expected_size: 3,
                    dest: tmp.path().join("dl").join("doc.pdf"),
                },
            );
            phone.accept_files(desk.self_id(), "f1", true, "").unwrap();
        }
        _ => unreachable!(),
    }
    match wait_for(&mut ed, "accept", |e| {
        matches!(e, Event::FileAccepted { .. })
    })
    .await
    {
        Event::FileAccepted { accept, .. } => assert!(accept.accepted),
        _ => unreachable!(),
    }
    desk.send_stream(
        phone.self_id(),
        OutgoingStream {
            purpose: StreamPurpose::File,
            ref_id: "f1".into(),
            index: 0,
            name: "doc.pdf".into(),
            mime: "application/pdf".into(),
            source: StreamSource::Bytes(b"PDF".to_vec()),
        },
    )
    .unwrap();
    wait_for(&mut ep, "file in", |e| {
        matches!(
            e,
            Event::StreamFinished {
                direction: StreamDirection::In,
                error: None,
                ..
            }
        )
    })
    .await;
    assert_eq!(
        std::fs::read(tmp.path().join("dl").join("doc.pdf")).unwrap(),
        b"PDF"
    );

    // Photos.
    desk.media_query(
        phone.self_id(),
        pb::MediaQuery {
            request_id: "q1".into(),
            kind: pb::MediaKind::Image as i32,
            limit: 10,
            before_ms: 0,
            album: String::new(),
        },
    )
    .unwrap();
    wait_for(&mut ep, "query", |e| {
        matches!(e, Event::PeerRequest { request: PeerRequest::MediaQuery(q), .. } if q.request_id == "q1")
    })
    .await;
    phone
        .send(
            desk.self_id(),
            Msg::MediaItems(pb::MediaItems {
                request_id: "q1".into(),
                items: vec![pb::MediaItem {
                    id: "42".into(),
                    name: "IMG_42.jpg".into(),
                    ..Default::default()
                }],
                more: false,
            }),
        )
        .unwrap();
    wait_for(
        &mut ed,
        "items",
        |e| matches!(e, Event::MediaItems { items, .. } if items.items[0].id == "42"),
    )
    .await;
    desk.request_thumbnail(phone.self_id(), "42", 256).unwrap();
    wait_for(&mut ep, "thumb req", |e| {
        matches!(e, Event::PeerRequest { request: PeerRequest::Thumbnail(t), .. } if t.max_px == 256)
    })
    .await;
    desk.media_delete(phone.self_id(), "d1", vec!["42".into()])
        .unwrap();
    wait_for(&mut ep, "delete req", |e| {
        matches!(e, Event::PeerRequest { request: PeerRequest::MediaDelete(d), .. } if d.ids == vec!["42".to_string()])
    })
    .await;
    phone
        .send(
            desk.self_id(),
            Msg::MediaDeleteResult(pb::MediaDeleteResult {
                request_id: "d1".into(),
                deleted: vec![],
                failed: vec![],
                needs_confirmation: true,
            }),
        )
        .unwrap();
    wait_for(
        &mut ed,
        "delete result",
        |e| matches!(e, Event::MediaDeleteResult { result, .. } if result.needs_confirmation),
    )
    .await;
    phone
        .send(desk.self_id(), Msg::MediaChanged(pb::MediaChanged {}))
        .unwrap();
    wait_for(&mut ed, "media changed", |e| {
        matches!(e, Event::MediaChanged { .. })
    })
    .await;

    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn frames_are_gated_on_peer_capabilities() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    // A phone that only speaks M1 plus disconnect.
    let phone = start_core_with(tmp.path(), "Phone", DeviceKind::Phone, |c| {
        c.capabilities = [
            "pair.commit",
            "battery",
            "deviceinfo",
            "notifications",
            "blobs",
            "disconnect",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
    })
    .await;
    connect_and_pair(&desk, &phone).await;
    assert!(matches!(
        desk.request_conversations(phone.self_id(), 0),
        Err(Error::Unsupported(c)) if c == "messages"
    ));
    assert!(matches!(
        desk.send_clipboard(phone.self_id(), "x"),
        Err(Error::Unsupported(c)) if c == "clipboard"
    ));
    assert!(matches!(
        desk.send_stream(
            phone.self_id(),
            OutgoingStream {
                purpose: StreamPurpose::File,
                ref_id: "x".into(),
                index: 0,
                name: String::new(),
                mime: String::new(),
                source: StreamSource::Bytes(vec![]),
            }
        ),
        Err(Error::Unsupported(c)) if c == "streams"
    ));
    assert!(!desk.peer_has_capability(phone.self_id(), "photos"));
    assert!(desk.peer_has_capability(phone.self_id(), "battery"));
    // Allowed frames still work.
    desk.dismiss_notification(phone.self_id(), "k").unwrap();
    desk.shutdown();
    phone.shutdown();
}
