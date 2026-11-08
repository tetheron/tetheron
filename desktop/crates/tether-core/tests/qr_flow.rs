// SPDX-License-Identifier: GPL-3.0-or-later
//! QR fast path: the "phone" scans the desktop's URI, connects to the first
//! address and proves knowledge of the secret; no SAS is shown anywhere.

mod common;

use tether_core::pairing::{QrPayload, QrSecret};
use tether_core::{DeviceKind, Event};

use common::*;

#[tokio::test]
async fn qr_pairing_without_sas() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    let uri = desk.generate_pairing_qr();
    let payload = QrPayload::parse(&uri).unwrap();
    assert_eq!(payload.device_id, desk.self_id());
    assert_eq!(payload.name, "Desk");
    assert_eq!(
        payload.addrs,
        vec![format!("127.0.0.1:{}", desk.listen_port()).parse().unwrap()]
    );

    // The phone dials the first address from the QR, then requests pairing with the proof.
    phone
        .add_manual_address(&payload.addrs[0].to_string())
        .await
        .unwrap();
    wait_until(&phone, "phone connected", |c| {
        c.device(desk.self_id()).is_some_and(|d| d.connected)
    })
    .await;
    phone
        .request_pair_with_qr(desk.self_id(), &payload.secret)
        .await
        .unwrap();

    wait_for(&mut ed, "qr started", |e| {
        matches!(e, Event::QrPairingStarted { .. })
    })
    .await;
    let mut saw_sas = false;
    for (rx, what) in [(&mut ed, "desk"), (&mut ep, "phone")] {
        let ev = wait_for(rx, what, |e| {
            matches!(
                e,
                Event::PairingFinished { .. } | Event::PairingSasReady { .. }
            )
        })
        .await;
        match ev {
            Event::PairingFinished {
                success, reason, ..
            } => assert!(success, "{what}: {reason}"),
            Event::PairingSasReady { .. } => saw_sas = true,
            _ => unreachable!(),
        }
    }
    assert!(!saw_sas, "QR path must not show a SAS");
    assert!(desk.device(phone.self_id()).unwrap().paired);
    assert!(phone.device(desk.self_id()).unwrap().paired);

    // The secret is single-use: a second attempt with the same proof is rejected.
    let desk2 = start_core(tmp.path(), "Desk2", DeviceKind::Desktop).await;
    let mut e2 = desk2.subscribe();
    desk2
        .add_manual_address(&payload.addrs[0].to_string())
        .await
        .unwrap();
    wait_until(&desk2, "desk2 connected", |c| {
        c.device(desk.self_id()).is_some_and(|d| d.connected)
    })
    .await;
    desk2
        .request_pair_with_qr(desk.self_id(), &payload.secret)
        .await
        .unwrap();
    match wait_for(&mut e2, "mismatch", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await
    {
        Event::PairingFinished {
            success, reason, ..
        } => {
            assert!(!success);
            assert_eq!(reason, "mismatch");
        }
        _ => unreachable!(),
    }

    desk.shutdown();
    phone.shutdown();
    desk2.shutdown();
}

#[tokio::test]
async fn wrong_secret_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    let mut ep = phone.subscribe();
    let uri = desk.generate_pairing_qr();
    let payload = QrPayload::parse(&uri).unwrap();
    connect(&phone, &desk).await;
    let wrong = QrSecret::generate();
    phone
        .request_pair_with_qr(desk.self_id(), wrong.bytes())
        .await
        .unwrap();
    match wait_for(&mut ep, "mismatch", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await
    {
        Event::PairingFinished {
            success, reason, ..
        } => {
            assert!(!success);
            assert_eq!(reason, "mismatch");
        }
        _ => unreachable!(),
    }
    assert!(!desk.device(phone.self_id()).unwrap().paired);
    // The real secret is still valid after a failed attempt with a wrong one.
    phone
        .request_pair_with_qr(desk.self_id(), &payload.secret)
        .await
        .unwrap();
    match wait_for(&mut ep, "paired", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await
    {
        Event::PairingFinished { success, .. } => assert!(success),
        _ => unreachable!(),
    }
    desk.shutdown();
    phone.shutdown();
}
