// SPDX-License-Identifier: GPL-3.0-or-later
//! Pair / unpair / disconnect state matrix (docs/handoff.md, ADR-0012):
//! initiator desktop or phone × peer connected or offline × paired or unpaired.

mod common;

use std::time::Duration;

use tether_core::{DeviceKind, Event, PairState, Paths, TrustStore};

use common::*;

/// Time within which an M1 peer would have redialled (its backoff starts at 1 s).
const NO_REDIAL_WINDOW: Duration = Duration::from_millis(2500);

#[tokio::test]
async fn desktop_disconnect_holds_both_sides_and_connect_clears_it() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ep = phone.subscribe();

    desk.disconnect(phone.self_id()).unwrap();
    match wait_for(&mut ep, "phone sees Disconnect", |e| {
        matches!(e, Event::PeerDisconnected { .. })
    })
    .await
    {
        Event::PeerDisconnected {
            hold_seconds,
            reason,
            ..
        } => {
            assert_eq!(hold_seconds, 0);
            assert_eq!(reason, "user");
        }
        _ => unreachable!(),
    }
    wait_until(&desk, "desk disconnected", |c| {
        c.device(phone.self_id()).is_some_and(|d| !d.connected)
    })
    .await;
    wait_until(&phone, "phone disconnected", |c| {
        c.device(desk.self_id()).is_some_and(|d| !d.connected)
    })
    .await;
    let pd = desk.device(phone.self_id()).unwrap();
    assert!(pd.held && pd.paired, "desk holds and stays paired");
    let dp = phone.device(desk.self_id()).unwrap();
    assert!(dp.held && dp.paired, "phone holds and stays paired");

    // Neither side redials while held.
    assert_stable(&desk, "desk stays disconnected", NO_REDIAL_WINDOW, |c| {
        c.device(phone.self_id())
            .is_some_and(|d| !d.connected && d.held)
    })
    .await;
    assert!(!phone.device(desk.self_id()).unwrap().connected);

    // Connect clears the hold on the initiator; the inbound session clears it on the peer.
    desk.connect(phone.self_id()).unwrap();
    wait_until(&desk, "desk reconnected", |c| {
        c.device(phone.self_id())
            .is_some_and(|d| d.connected && !d.held)
    })
    .await;
    wait_until(&phone, "phone reconnected", |c| {
        c.device(desk.self_id())
            .is_some_and(|d| d.connected && !d.held)
    })
    .await;
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn phone_disconnect_holds_desktop_until_phone_connects() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ed = desk.subscribe();

    phone.disconnect(desk.self_id()).unwrap();
    wait_for(&mut ed, "desk sees Disconnect", |e| {
        matches!(e, Event::PeerDisconnected { .. })
    })
    .await;
    wait_until(&desk, "desk disconnected+held", |c| {
        c.device(phone.self_id())
            .is_some_and(|d| !d.connected && d.held)
    })
    .await;
    assert_stable(&desk, "desk does not redial", NO_REDIAL_WINDOW, |c| {
        c.device(phone.self_id()).is_some_and(|d| !d.connected)
    })
    .await;
    assert!(phone.device(desk.self_id()).unwrap().held);

    phone.connect(desk.self_id()).unwrap();
    wait_until(&desk, "desk reconnected", |c| {
        c.device(phone.self_id())
            .is_some_and(|d| d.connected && !d.held)
    })
    .await;
    assert!(!phone.device(desk.self_id()).unwrap().held);
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn disconnect_while_peer_offline_holds_and_connect_resumes() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;

    // Phone goes away without saying so (crash / out of range).
    let phone_port = phone.listen_port();
    phone.shutdown();
    wait_until(&desk, "desk noticed", |c| {
        c.device(phone.self_id()).is_some_and(|d| !d.connected)
    })
    .await;
    desk.disconnect(phone.self_id()).unwrap();
    assert!(desk.device(phone.self_id()).unwrap().held);

    // Phone comes back (same identity, same port); desk must not dial it while held.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let phone2 = start_core_with(tmp.path(), "Phone", DeviceKind::Phone, |c| {
        c.port = phone_port;
    })
    .await;
    // phone2 has no address for the desk (nothing dialled it yet), so only the
    // desk could reconnect, and it is held.
    assert_stable(&desk, "desk stays held", NO_REDIAL_WINDOW, |c| {
        c.device(phone.self_id())
            .is_some_and(|d| !d.connected && d.held)
    })
    .await;
    desk.connect(phone.self_id()).unwrap();
    wait_until(&desk, "desk reconnected to phone2", |c| {
        c.device(phone2.self_id())
            .is_some_and(|d| d.connected && d.paired && !d.held)
    })
    .await;
    desk.shutdown();
    phone2.shutdown();
}

#[tokio::test]
async fn shutdown_sends_disconnect_and_restart_reconnects() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ep = phone.subscribe();

    desk.shutdown();
    match wait_for(&mut ep, "shutdown Disconnect", |e| {
        matches!(e, Event::PeerDisconnected { .. })
    })
    .await
    {
        Event::PeerDisconnected { reason, .. } => assert_eq!(reason, "shutdown"),
        _ => unreachable!(),
    }
    wait_until(&phone, "phone holds", |c| {
        c.device(desk.self_id())
            .is_some_and(|d| !d.connected && d.held)
    })
    .await;

    // The desk restarts (same identity, same trust store) and dials the paired phone;
    // the inbound session lifts the phone's hold.
    let desk2 = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    assert_eq!(desk2.self_id(), desk.self_id());
    assert!(desk2.device(phone.self_id()).unwrap().paired);
    // desk2 only knows the phone's address once it learns it; feed it like discovery would.
    desk2
        .add_manual_address(&format!("127.0.0.1:{}", phone.listen_port()))
        .await
        .unwrap();
    wait_until(&phone, "phone reconnected, hold lifted", |c| {
        c.device(desk.self_id())
            .is_some_and(|d| d.connected && !d.held)
    })
    .await;
    desk2.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn peer_without_disconnect_capability_gets_old_behaviour() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core_with(tmp.path(), "Phone", DeviceKind::Phone, |c| {
        c.capabilities.retain(|c| c != "disconnect");
    })
    .await;
    connect_and_pair(&desk, &phone).await;
    assert!(!desk
        .device(phone.self_id())
        .unwrap()
        .capabilities
        .iter()
        .any(|c| c == "disconnect"));

    desk.disconnect(phone.self_id()).unwrap();
    wait_until(&desk, "desk disconnected", |c| {
        c.device(phone.self_id()).is_some_and(|d| !d.connected)
    })
    .await;
    assert!(
        !desk.device(phone.self_id()).unwrap().held,
        "no hold against an M1 peer"
    );
    // The M1 peer redials after its 1 s backoff and the desk accepts it.
    wait_until(&desk, "M1 peer redialled", |c| {
        c.device(phone.self_id()).is_some_and(|d| d.connected)
    })
    .await;
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn unpair_while_peer_offline_delivers_unpair_on_next_contact() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;

    phone.shutdown();
    wait_until(&desk, "desk noticed", |c| {
        c.device(phone.self_id()).is_some_and(|d| !d.connected)
    })
    .await;
    desk.unpair(phone.self_id()).unwrap();
    assert!(!desk.device(phone.self_id()).unwrap().paired);

    // The phone comes back still trusting the desk and dials it.
    let phone2 = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    assert!(phone2.device(desk.self_id()).unwrap().paired);
    phone2
        .add_manual_address(&format!("127.0.0.1:{}", desk.listen_port()))
        .await
        .unwrap();
    wait_until(&phone2, "phone unpaired by pending Unpair", |c| {
        c.device(desk.self_id()).is_some_and(|d| !d.paired)
    })
    .await;
    assert!(
        !TrustStore::load(&Paths::with_root(&tmp.path().join("Phone")).trusted_file())
            .unwrap()
            .contains(desk.self_id())
    );
    // No reconnect loop: both sides settle disconnected and unpaired.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_stable(&phone2, "phone settles", NO_REDIAL_WINDOW, |c| {
        c.device(desk.self_id())
            .is_some_and(|d| !d.paired && !d.connected)
    })
    .await;
    assert!(!desk.device(phone2.self_id()).unwrap().connected);
    desk.shutdown();
    phone2.shutdown();
}

#[tokio::test]
async fn one_sided_unpair_while_connected_does_not_loop() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ed = desk.subscribe();

    phone.unpair(desk.self_id()).unwrap();
    wait_until(&desk, "desk unpaired", |c| {
        c.device(phone.self_id()).is_some_and(|d| !d.paired)
    })
    .await;
    wait_until(&desk, "desk disconnected", |c| {
        c.device(phone.self_id()).is_some_and(|d| !d.connected)
    })
    .await;

    // Count connection flips over the next seconds: a loop would show many.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut flips = 0;
    let mut last = false;
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, ed.recv()).await {
        if let Event::DeviceChanged(id) = ev {
            if id == phone.self_id() {
                let connected = desk.device(&id).map(|d| d.connected).unwrap_or(false);
                if connected != last {
                    flips += 1;
                    last = connected;
                }
            }
        }
    }
    assert!(
        flips == 0,
        "desk reconnected {flips} times after a one-sided unpair"
    );
    assert_eq!(
        desk.device(phone.self_id()).unwrap().pair_state,
        PairState::None
    );
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn repair_right_after_unpair_shows_sas_on_both_sides() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;

    desk.unpair(phone.self_id()).unwrap();
    wait_until(&phone, "phone unpaired", |c| {
        c.device(desk.self_id()).is_some_and(|d| !d.paired)
    })
    .await;
    wait_until(&desk, "desk disconnected", |c| {
        c.device(phone.self_id()).is_some_and(|d| !d.connected)
    })
    .await;

    // Re-pair at once: Connect brings an unpaired session up, then the SAS flow runs.
    desk.connect(phone.self_id()).unwrap();
    wait_until(&desk, "unpaired session up", |c| {
        c.device(phone.self_id())
            .is_some_and(|d| d.connected && !d.paired)
    })
    .await;
    pair(&desk, &phone).await;
    let pd = desk.device(phone.self_id()).unwrap();
    assert!(pd.paired && pd.connected && pd.sas.is_none());
    assert_eq!(pd.pair_state, PairState::Paired);
    let dp = phone.device(desk.self_id()).unwrap();
    assert!(dp.paired && dp.connected);
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn phone_initiated_pairing_then_phone_unpairs_offline_desk() {
    // Initiator = phone for pairing; later the phone unpairs while the desk is
    // offline and the desk learns it on next contact.
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_both(&phone, &desk).await;
    pair(&phone, &desk).await;

    desk.shutdown();
    wait_until(&phone, "phone noticed", |c| {
        c.device(desk.self_id()).is_some_and(|d| !d.connected)
    })
    .await;
    phone.unpair(desk.self_id()).unwrap();

    let desk2 = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    assert!(desk2.device(phone.self_id()).unwrap().paired);
    desk2
        .add_manual_address(&format!("127.0.0.1:{}", phone.listen_port()))
        .await
        .unwrap();
    wait_until(&desk2, "desk unpaired on contact", |c| {
        c.device(phone.self_id()).is_some_and(|d| !d.paired)
    })
    .await;
    desk2.shutdown();
    phone.shutdown();
}
