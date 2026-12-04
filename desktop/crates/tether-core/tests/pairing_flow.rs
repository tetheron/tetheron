// SPDX-License-Identifier: GPL-3.0-or-later
//! Two in-process endpoints: TLS, Hello, SAS pairing, battery, notifications
//! with icon blobs, actions, dismissal and unpairing.

mod common;

use sha2::{Digest, Sha256};
use tether_core::proto::v1::envelope::Msg;
use tether_core::proto::v1::{self as pb};
use tether_core::{DeviceKind, Event, PairState};

use common::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR tiny fake icon";

#[tokio::test]
async fn sas_pairing_and_notification_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    connect(&desk, &phone).await;
    let pd = desk.device(phone.self_id()).unwrap();
    assert_eq!(pd.name, "Phone");
    assert_eq!(pd.kind, DeviceKind::Phone);
    assert!(!pd.paired);
    assert!(pd.capabilities.iter().any(|c| c == "notifications"));

    // Unpaired sessions must not carry data frames: the peer closes on violation.
    // (Covered implicitly below: Battery before pairing would drop the session.)

    desk.request_pair(phone.self_id()).await.unwrap();
    let sas_d = match wait_for(&mut ed, "desk SAS", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await
    {
        Event::PairingSasReady {
            sas,
            initiated_by_us,
            ..
        } => {
            assert!(initiated_by_us);
            sas
        }
        _ => unreachable!(),
    };
    let sas_p = match wait_for(&mut ep, "phone SAS", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await
    {
        Event::PairingSasReady {
            sas,
            initiated_by_us,
            ..
        } => {
            assert!(!initiated_by_us);
            sas
        }
        _ => unreachable!(),
    };
    assert_eq!(sas_d, sas_p);
    assert_eq!(sas_d.len(), 6);
    assert_eq!(
        desk.device(phone.self_id()).unwrap().pair_state,
        PairState::Confirming
    );
    assert_eq!(
        phone.device(desk.self_id()).unwrap().pair_state,
        PairState::RequestedByPeer
    );
    assert_eq!(
        phone.device(desk.self_id()).unwrap().sas.as_deref(),
        Some(sas_p.as_str())
    );

    phone.confirm_pair(desk.self_id()).unwrap();
    desk.confirm_pair(phone.self_id()).unwrap();
    for (rx, what) in [(&mut ed, "desk paired"), (&mut ep, "phone paired")] {
        match wait_for(rx, what, |e| matches!(e, Event::PairingFinished { .. })).await {
            Event::PairingFinished {
                success, reason, ..
            } => assert!(success, "{what}: {reason}"),
            _ => unreachable!(),
        }
    }
    let pd = desk.device(phone.self_id()).unwrap();
    assert!(pd.paired && pd.connected);
    assert_eq!(pd.pair_state, PairState::Paired);
    assert!(pd.sas.is_none());
    assert!(phone.device(desk.self_id()).unwrap().paired);

    // Trusted records exist on disk for both sides.
    let desk_trust =
        tether_core::TrustStore::load(&tempfile_paths(tmp.path(), "Desk").trusted_file()).unwrap();
    assert!(desk_trust.contains(phone.self_id()));
    assert_eq!(desk_trust.get(phone.self_id()).unwrap().kind, "phone");
    let phone_trust =
        tether_core::TrustStore::load(&tempfile_paths(tmp.path(), "Phone").trusted_file()).unwrap();
    assert!(phone_trust.contains(desk.self_id()));

    // Battery flows phone -> desk.
    phone
        .send(
            desk.self_id(),
            Msg::Battery(pb::Battery {
                level: 42,
                charging: true,
                low: false,
            }),
        )
        .unwrap();
    wait_until(&desk, "battery", |c| {
        c.device(phone.self_id())
            .and_then(|d| d.battery)
            .is_some_and(|b| b.level == 42 && b.charging)
    })
    .await;

    // DeviceInfo.
    phone
        .send(
            desk.self_id(),
            Msg::DeviceInfo(pb::DeviceInfo {
                model: "SM-TEST".into(),
                manufacturer: "Samsung".into(),
                os_version: "Android 14".into(),
                sdk_int: 34,
                phone_number: String::new(),
            }),
        )
        .unwrap();
    wait_until(&desk, "device info", |c| {
        c.device(phone.self_id())
            .and_then(|d| d.info)
            .is_some_and(|i| i.model == "SM-TEST")
    })
    .await;

    // Notification with an icon: desk requests the blob, phone answers, desk emits with icon path.
    let hash = hex::encode(Sha256::digest(PNG));
    let posted = pb::NotificationPosted {
        key: "0|com.example|1".into(),
        package: "com.example".into(),
        app_name: "Example".into(),
        title: "Alice".into(),
        text: "hi there".into(),
        icon_hash: hash.clone(),
        conversation: true,
        has_content_intent: true,
        actions: vec![pb::NotificationAction {
            index: 0,
            title: "Reply".into(),
            remote_input: true,
            result_key: "k".into(),
            placeholder: "Reply…".into(),
        }],
        ..Default::default()
    };
    phone
        .send(desk.self_id(), Msg::NotificationPosted(posted.clone()))
        .unwrap();
    match wait_for(&mut ep, "blob request", |e| {
        matches!(e, Event::BlobRequested { .. })
    })
    .await
    {
        Event::BlobRequested { hash: h, device_id } => {
            assert_eq!(h, hash);
            assert_eq!(device_id, desk.self_id());
        }
        _ => unreachable!(),
    }
    phone
        .send(
            desk.self_id(),
            Msg::Blob(pb::Blob {
                hash: hash.clone(),
                mime: "image/png".into(),
                data: PNG.to_vec(),
                not_found: false,
            }),
        )
        .unwrap();
    match wait_for(&mut ed, "notification", |e| {
        matches!(e, Event::NotificationPosted { .. })
    })
    .await
    {
        Event::NotificationPosted { notification, .. } => {
            assert_eq!(notification.posted, posted);
            let icon = notification.icon_path.expect("icon resolved");
            assert!(icon.ends_with(format!("{hash}.png")));
            assert_eq!(std::fs::read(&icon).unwrap(), PNG);
        }
        _ => unreachable!(),
    }
    assert_eq!(desk.notifications(phone.self_id()).len(), 1);

    // Action + reply text desk -> phone.
    desk.activate_notification(phone.self_id(), &posted.key, 0, "hello back")
        .unwrap();
    match wait_for(&mut ep, "action", |e| {
        matches!(e, Event::NotificationActionRequested { .. })
    })
    .await
    {
        Event::NotificationActionRequested {
            key,
            index,
            reply_text,
            ..
        } => {
            assert_eq!(key, posted.key);
            assert_eq!(index, 0);
            assert_eq!(reply_text, "hello back");
        }
        _ => unreachable!(),
    }
    desk.activate_notification(phone.self_id(), &posted.key, -1, "")
        .unwrap();
    wait_for(&mut ep, "open", |e| {
        matches!(e, Event::NotificationActionRequested { index: -1, .. })
    })
    .await;

    // Dismiss desk -> phone, removal phone -> desk.
    desk.dismiss_notification(phone.self_id(), &posted.key)
        .unwrap();
    wait_for(&mut ep, "dismiss", |e| {
        matches!(e, Event::NotificationDismissRequested { .. })
    })
    .await;
    phone
        .send(
            desk.self_id(),
            Msg::NotificationRemoved(pb::NotificationRemoved {
                key: posted.key.clone(),
                reason: 2,
            }),
        )
        .unwrap();
    match wait_for(&mut ed, "removed", |e| {
        matches!(e, Event::NotificationRemoved { .. })
    })
    .await
    {
        Event::NotificationRemoved { key, reason, .. } => {
            assert_eq!(key, posted.key);
            assert_eq!(reason, 2);
        }
        _ => unreachable!(),
    }
    assert!(desk.notifications(phone.self_id()).is_empty());

    // Unpair from the desk; the phone drops its record too.
    desk.unpair(phone.self_id()).unwrap();
    wait_until(&phone, "phone unpaired", |c| {
        c.device(desk.self_id()).is_some_and(|d| !d.paired)
    })
    .await;
    wait_until(&desk, "desk disconnected", |c| {
        c.device(phone.self_id()).is_some_and(|d| !d.connected)
    })
    .await;
    assert!(
        !tether_core::TrustStore::load(&tempfile_paths(tmp.path(), "Phone").trusted_file())
            .unwrap()
            .contains(desk.self_id())
    );

    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn unpaired_data_frame_is_ignored_and_answered_with_unpair() {
    // docs/reference/protocol.md "Stale trust": a restricted frame on an unpaired session is
    // ignored, answered with a single Unpair, and the connection stays open.
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect(&desk, &phone).await;
    for _ in 0..3 {
        phone
            .send(
                desk.self_id(),
                Msg::Battery(pb::Battery {
                    level: 1,
                    charging: false,
                    low: true,
                }),
            )
            .unwrap();
    }
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let seen_by_desk = desk.device(phone.self_id()).unwrap();
    assert!(seen_by_desk.connected, "desk must keep the session open");
    assert!(
        seen_by_desk.battery.is_none(),
        "restricted frame must be ignored"
    );
    let seen_by_phone = phone.device(desk.self_id()).unwrap();
    assert!(
        seen_by_phone.connected,
        "Unpair reply must not drop the session either"
    );
    assert!(!seen_by_phone.paired);
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn reject_ends_pairing() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();
    connect(&desk, &phone).await;
    phone.request_pair(desk.self_id()).await.unwrap();
    wait_for(&mut ed, "sas", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await;
    desk.reject_pair(phone.self_id()).unwrap();
    match wait_for(&mut ep, "finished", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await
    {
        Event::PairingFinished {
            success, reason, ..
        } => {
            assert!(!success);
            assert_eq!(reason, "user");
        }
        _ => unreachable!(),
    }
    assert_eq!(
        desk.device(phone.self_id()).unwrap().pair_state,
        PairState::None
    );
    assert!(!phone.device(desk.self_id()).unwrap().paired);
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn pairing_survives_a_duplicate_connection() {
    // Both sides dialling each other during a pairing replaces (or quietly drops)
    // one connection; the pairing must continue on whichever session remains.
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();
    connect(&phone, &desk).await;
    phone.request_pair(desk.self_id()).await.unwrap();
    wait_for(&mut ed, "sas on desk", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await;
    wait_for(&mut ep, "sas on phone", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await;
    // The desk now dials the phone too: a duplicate session for the same peer.
    desk.add_manual_address(&format!("127.0.0.1:{}", phone.listen_port()))
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(
        desk.device(phone.self_id()).unwrap().pair_state,
        PairState::RequestedByPeer,
        "pairing must survive the duplicate connection"
    );
    desk.confirm_pair(phone.self_id()).unwrap();
    phone.confirm_pair(desk.self_id()).unwrap();
    for (rx, what) in [(&mut ed, "desk paired"), (&mut ep, "phone paired")] {
        match wait_for(rx, what, |e| matches!(e, Event::PairingFinished { .. })).await {
            Event::PairingFinished {
                success, reason, ..
            } => assert!(success, "{what}: {reason}"),
            _ => unreachable!(),
        }
    }
    assert!(desk.device(phone.self_id()).unwrap().paired);
    assert!(phone.device(desk.self_id()).unwrap().paired);
    desk.shutdown();
    phone.shutdown();
}

fn tempfile_paths(root: &std::path::Path, name: &str) -> tether_core::Paths {
    tether_core::Paths::with_root(&root.join(name))
}
