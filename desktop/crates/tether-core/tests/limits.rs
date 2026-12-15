// SPDX-License-Identifier: GPL-3.0-or-later
//! Limits for peers that are not paired (docs/reference/protocol.md "Limits
//! before pairing", ADR-0020), seen from the network. The arithmetic of the
//! waiting times (doubling, reset after an hour) is unit-tested in
//! `src/limits.rs` with a clock passed in; here every step is a real
//! connection to a `Core`. Peers come from different loopback addresses
//! (`127.0.0.x`), which the core sees as different remote addresses.

mod common;

use std::time::Duration;

use sha2::{Digest, Sha256};
use tether_core::limits::{
    MAX_HANDSHAKES, MAX_HANDSHAKES_PER_IP, MAX_UNPAIRED_SESSIONS, MAX_UNPAIRED_SESSIONS_PER_IP,
    PAIR_REQUESTS_PER_WINDOW, REVEAL_TIMEOUT,
};
use tether_core::pairing::random_nonce;
use tether_core::proto::v1::envelope::Msg;
use tether_core::proto::v1::{self as pb};
use tether_core::{DeviceKind, Event, Identity};

use common::*;

const SHORT: Duration = Duration::from_millis(400);

async fn desk(tmp: &tempfile::TempDir) -> tether_core::Core {
    start_core(tmp.path(), "Desk", DeviceKind::Desktop).await
}

fn is_pairing_event(e: &Event) -> bool {
    matches!(
        e,
        Event::PairingSasReady { .. } | Event::PairingFinished { .. }
    )
}

/// Bring a hand-driven peer's code request to the point where the core shows
/// the code.
async fn request_and_reveal(raw: &mut RawPeer) {
    let nonce = random_nonce();
    raw.send_commitment(&nonce).await;
    raw.expect_response().await;
    raw.send_reveal(&nonce).await;
}

#[tokio::test]
async fn handshake_cap_per_address() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    // Four connections that never start TLS hold the address's slots.
    let mut idle = Vec::new();
    for _ in 0..MAX_HANDSHAKES_PER_IP {
        idle.push(tcp_from(&desk, "127.0.0.1").await);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut fifth = tcp_from(&desk, "127.0.0.1").await;
    assert!(
        is_closed_within(&mut fifth, Duration::from_secs(2)).await,
        "the fifth connection from one address must be closed at once"
    );
    for c in &mut idle {
        assert!(
            !is_closed_within(c, Duration::from_millis(50)).await,
            "connections under the cap stay"
        );
    }
    // Another address is not affected and gets a session.
    let mut other = RawPeer::connect(&desk, "127.0.0.2").await;
    other.expect_alive_and_quiet().await;
    // A freed slot can be used again.
    idle.pop();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut again = RawPeer::connect(&desk, "127.0.0.1").await;
    again.expect_alive_and_quiet().await;
    desk.shutdown();
}

#[tokio::test]
async fn handshake_cap_in_total() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut idle = Vec::new();
    let addresses = MAX_HANDSHAKES / MAX_HANDSHAKES_PER_IP;
    for a in 0..addresses {
        for _ in 0..MAX_HANDSHAKES_PER_IP {
            idle.push(tcp_from(&desk, &format!("127.0.1.{}", a + 1)).await);
        }
    }
    assert_eq!(idle.len(), MAX_HANDSHAKES);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut extra = tcp_from(&desk, "127.0.2.1").await;
    assert!(
        is_closed_within(&mut extra, Duration::from_secs(2)).await,
        "the 33rd connection in handshake must be closed at once"
    );
    for c in &mut idle {
        assert!(!is_closed_within(c, Duration::from_millis(10)).await);
    }
    desk.shutdown();
}

#[tokio::test]
async fn untrusted_first_frame_over_64k_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut raw = RawPeer::tls(&desk, "127.0.0.1", Identity::generate().unwrap()).await;
    // Only the length prefix: the core must hang up on it, not wait for (or
    // make room for) the announced bytes.
    raw.send_bytes(&(64 * 1024 + 1u32).to_be_bytes()).await;
    assert!(matches!(
        raw.recv_within(Duration::from_secs(3)).await,
        Got::Closed
    ));
    desk.shutdown();
}

#[tokio::test]
async fn unpaired_session_frame_over_64k_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    raw.expect_alive_and_quiet().await;
    raw.send_bytes(&(64 * 1024 + 1u32).to_be_bytes()).await;
    assert!(matches!(
        raw.recv_within(Duration::from_secs(3)).await,
        Got::Closed
    ));
    // A full-size frame of exactly 64 KiB is still read (and, being a frame an
    // unpaired session may not carry, answered with one Unpair).
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    let mut data = vec![0u8; 64 * 1024 - 64];
    let blob = |data: Vec<u8>| {
        Msg::Blob(pb::Blob {
            hash: "h".into(),
            mime: String::new(),
            data,
            not_found: false,
        })
    };
    raw.send(blob(std::mem::take(&mut data))).await;
    assert!(matches!(raw.recv().await, Got::Frame(Msg::Unpair(_))));
    raw.expect_alive_and_quiet().await;
    desk.shutdown();
}

#[tokio::test]
async fn frame_limit_rises_when_pairing_completes() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect(&desk, &phone).await;
    pair(&desk, &phone).await;
    // The same sessions that were limited to 64 KiB a moment ago.
    let mut ed = desk.subscribe();
    let data: Vec<u8> = (0..1_000_000u32).map(|i| (i % 253) as u8).collect();
    let hash = hex::encode(Sha256::digest(&data));
    phone
        .send(
            desk.self_id(),
            Msg::Blob(pb::Blob {
                hash: hash.clone(),
                mime: "image/png".into(),
                data,
                not_found: false,
            }),
        )
        .unwrap();
    wait_for(
        &mut ed,
        "1 MB blob",
        |e| matches!(e, Event::BlobReceived { hash: h, .. } if *h == hash),
    )
    .await;
    assert!(desk.device(phone.self_id()).unwrap().connected);
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn stream_connection_from_a_stranger_is_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut raw = RawPeer::tls(&desk, "127.0.0.1", Identity::generate().unwrap()).await;
    raw.send(Msg::StreamOpen(pb::StreamOpen {
        ref_id: "x".into(),
        size: 10,
        ..Default::default()
    }))
    .await;
    assert!(matches!(
        raw.recv_within(Duration::from_secs(3)).await,
        Got::Closed
    ));
    desk.shutdown();
}

#[tokio::test]
async fn unpaired_sessions_in_total_replace_the_oldest() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut peers = Vec::new();
    for n in 0..MAX_UNPAIRED_SESSIONS {
        let p = RawPeer::connect(&desk, &format!("127.0.3.{}", n + 1)).await;
        let id = p.id().to_string();
        wait_until(&desk, "session up", |c| {
            c.device(&id).is_some_and(|d| d.connected)
        })
        .await;
        peers.push(p);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The second-oldest starts pairing; the oldest stays idle.
    peers[1].send_commitment(&random_nonce()).await;
    peers[1].expect_response().await;

    // Ninth session: the oldest idle one makes room.
    let mut ninth = RawPeer::connect(&desk, "127.0.3.100").await;
    ninth.expect_alive_and_quiet().await;
    peers[0].expect_closed().await;
    let first_id = peers[0].id().to_string();
    wait_until(&desk, "replaced session down", |c| {
        c.device(&first_id).is_some_and(|d| !d.connected)
    })
    .await;

    // Tenth: the session that is pairing is skipped; the third goes.
    let mut tenth = RawPeer::connect(&desk, "127.0.3.101").await;
    tenth.expect_alive_and_quiet().await;
    peers[2].expect_closed().await;
    peers[1].expect_alive_and_quiet().await;
    for p in peers.iter_mut().skip(3) {
        p.expect_alive_and_quiet().await;
    }
    let connected = desk.devices().iter().filter(|d| d.connected).count();
    assert_eq!(connected, MAX_UNPAIRED_SESSIONS);
    desk.shutdown();
}

#[tokio::test]
async fn unpaired_sessions_per_address() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut peers = Vec::new();
    for _ in 0..MAX_UNPAIRED_SESSIONS_PER_IP {
        let p = RawPeer::connect(&desk, "127.0.4.1").await;
        let id = p.id().to_string();
        wait_until(&desk, "session up", |c| {
            c.device(&id).is_some_and(|d| d.connected)
        })
        .await;
        peers.push(p);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mut third = RawPeer::connect(&desk, "127.0.4.1").await;
    third.expect_alive_and_quiet().await;
    peers[0].expect_closed().await;
    peers[1].expect_alive_and_quiet().await;
    // Another address still has room.
    let mut other = RawPeer::connect(&desk, "127.0.4.2").await;
    other.expect_alive_and_quiet().await;
    desk.shutdown();
}

/// Sessions with a paired device are outside the cap and are never replaced.
#[tokio::test]
async fn paired_session_is_not_counted_or_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect(&desk, &phone).await;
    pair(&desk, &phone).await;
    let mut peers = Vec::new();
    for n in 0..MAX_UNPAIRED_SESSIONS + 3 {
        peers.push(RawPeer::connect(&desk, &format!("127.0.5.{}", n + 1)).await);
    }
    peers.last_mut().unwrap().expect_alive_and_quiet().await;
    assert_stable(&desk, "paired phone connected", SHORT, |c| {
        c.device(phone.self_id())
            .is_some_and(|d| d.connected && d.paired)
    })
    .await;
    let unpaired = desk
        .devices()
        .iter()
        .filter(|d| d.connected && !d.paired)
        .count();
    assert_eq!(unpaired, MAX_UNPAIRED_SESSIONS);
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn five_pairing_requests_a_minute_per_address() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    // Old-style requests are answered and forgotten, so each one is a new
    // request with nothing else in the way.
    let old_style = || {
        Msg::PairRequest(pb::PairRequest {
            nonce: random_nonce().to_vec(),
            qr_proof: Vec::new(),
            commitment: Vec::new(),
        })
    };
    for _ in 0..PAIR_REQUESTS_PER_WINDOW {
        raw.send(old_style()).await;
        assert_eq!(raw.expect_reject().await, "upgrade");
    }
    while let Ok(e) = ev.try_recv() {
        drop(e);
    }
    raw.send(old_style()).await;
    assert_eq!(raw.expect_reject().await, "rate");
    // A proper request is over the limit as well, and raises nothing.
    raw.send_commitment(&random_nonce()).await;
    assert_eq!(raw.expect_reject().await, "rate");
    assert_no_event(
        &mut ev,
        "event over the rate limit",
        SHORT,
        is_pairing_event,
    )
    .await;
    // The limit is per address: another address, another identity gets through.
    let mut other = RawPeer::connect(&desk, "127.0.0.2").await;
    other.send_commitment(&random_nonce()).await;
    other.expect_response().await;
    // And the local user can still start a pairing with the limited peer.
    let id = raw.id().to_string();
    desk.request_pair(&id).await.unwrap();
    assert!(matches!(raw.recv().await, Got::Frame(Msg::PairRequest(_))));
    desk.shutdown();
}

#[tokio::test]
async fn one_code_prompt_at_a_time() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let mut first = RawPeer::connect(&desk, "127.0.0.1").await;
    let mut second = RawPeer::connect(&desk, "127.0.0.2").await;
    request_and_reveal(&mut first).await;
    wait_for(&mut ev, "first prompt", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await;
    second.send_commitment(&random_nonce()).await;
    assert_eq!(second.expect_reject().await, "busy");
    // An old-style request is `busy` as well: that check comes first.
    second
        .send(Msg::PairRequest(pb::PairRequest {
            nonce: random_nonce().to_vec(),
            qr_proof: Vec::new(),
            commitment: Vec::new(),
        }))
        .await;
    assert_eq!(second.expect_reject().await, "busy");
    // The peer whose pairing is running asks again: ignored, not rejected.
    first.send_commitment(&random_nonce()).await;
    first.expect_alive_and_quiet().await;
    assert_no_event(&mut ev, "second prompt", SHORT, is_pairing_event).await;
    assert!(desk.device(second.id()).unwrap().sas.is_none());
    // `busy` is not a rejection: once the prompt is gone the second gets in.
    first
        .send(Msg::PairReject(pb::PairReject {
            reason: "user".into(),
        }))
        .await;
    wait_for(&mut ev, "first finished", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await;
    request_and_reveal(&mut second).await;
    wait_for(&mut ev, "second prompt", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await;
    desk.shutdown();
}

/// The slot is also held between the request and the reveal, where nothing
/// is on screen yet; a peer that never reveals loses it after 10 s.
#[tokio::test]
async fn request_without_reveal_frees_the_slot_after_ten_seconds() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let mut silent = RawPeer::connect(&desk, "127.0.0.1").await;
    let mut other = RawPeer::connect(&desk, "127.0.0.2").await;
    silent.send_commitment(&random_nonce()).await;
    silent.expect_response().await;
    other.send_commitment(&random_nonce()).await;
    assert_eq!(other.expect_reject().await, "busy");
    match silent
        .recv_within(REVEAL_TIMEOUT + Duration::from_secs(3))
        .await
    {
        Got::Frame(Msg::PairReject(r)) => assert_eq!(r.reason, "timeout"),
        other => panic!("expected PairReject, got {other:?}"),
    }
    request_and_reveal(&mut other).await;
    let shown = wait_for(&mut ev, "prompt", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await;
    assert!(
        matches!(&shown, Event::PairingSasReady { device_id, .. } if device_id == other.id()),
        "{shown:?}"
    );
    // The timeout counted as a rejection for the silent peer.
    silent.send_commitment(&random_nonce()).await;
    assert_eq!(silent.expect_reject().await, "rate");
    desk.shutdown();
}

#[tokio::test]
async fn rejection_starts_a_waiting_time_by_address_and_device_id() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    // An identity on disk, so the same device can come back from elsewhere.
    let key_dir = tmp.path().join("raw-identity");
    std::fs::create_dir_all(&key_dir).unwrap();
    let identity = || Identity::load_or_create(&key_dir).unwrap();

    let mut raw = RawPeer::connect_as(&desk, "127.0.0.1", identity(), &["pair.commit"]).await;
    let id = raw.id().to_string();
    request_and_reveal(&mut raw).await;
    wait_for(&mut ev, "prompt", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await;
    desk.reject_pair(&id).unwrap();
    assert_eq!(raw.expect_reject().await, "user");
    wait_for(&mut ev, "finished", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await;

    // Same session again: no prompt, no event, `rate`.
    raw.send_commitment(&random_nonce()).await;
    assert_eq!(raw.expect_reject().await, "rate");
    // Another device from the same address.
    let mut neighbour = RawPeer::connect(&desk, "127.0.0.1").await;
    neighbour.send_commitment(&random_nonce()).await;
    assert_eq!(neighbour.expect_reject().await, "rate");
    // The same device from another address.
    drop(raw);
    let mut moved = RawPeer::connect_as(&desk, "127.0.0.9", identity(), &["pair.commit"]).await;
    assert_eq!(moved.id(), id);
    moved.send_commitment(&random_nonce()).await;
    assert_eq!(moved.expect_reject().await, "rate");
    // Someone unrelated is not held up.
    let mut stranger = RawPeer::connect(&desk, "127.0.0.3").await;
    stranger.send_commitment(&random_nonce()).await;
    stranger.expect_response().await;
    stranger
        .send(Msg::PairReject(pb::PairReject {
            reason: "user".into(),
        }))
        .await;
    wait_for(&mut ev, "stranger gave up", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await;
    assert_no_event(
        &mut ev,
        "event during the waiting time",
        SHORT,
        is_pairing_event,
    )
    .await;

    // A pairing the local user starts is not limited, and completing it
    // clears the waiting time for the device and its address.
    wait_until(&desk, "moved session up", |c| {
        c.device(&id).is_some_and(|d| d.connected)
    })
    .await;
    desk.request_pair(&id).await.unwrap();
    assert!(matches!(
        moved.recv().await,
        Got::Frame(Msg::PairRequest(_))
    ));
    let nonce_r = random_nonce();
    moved
        .send(Msg::PairResponse(pb::PairResponse {
            nonce: nonce_r.to_vec(),
            qr_accepted: false,
        }))
        .await;
    assert!(matches!(moved.recv().await, Got::Frame(Msg::PairReveal(_))));
    wait_for(&mut ev, "code", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await;
    moved.send(Msg::PairConfirm(pb::PairConfirm {})).await;
    desk.confirm_pair(&id).unwrap();
    let done = wait_for(&mut ev, "paired", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await;
    assert!(
        matches!(done, Event::PairingFinished { success: true, .. }),
        "{done:?}"
    );
    // 127.0.0.9 was only limited through the device id; it is free again.
    let mut after = RawPeer::connect(&desk, "127.0.0.9").await;
    after.send_commitment(&random_nonce()).await;
    after.expect_response().await;
    desk.shutdown();
}

/// A valid QR proof passes although the address is in a waiting time: the
/// local user put that code on the screen.
#[tokio::test]
async fn valid_qr_proof_is_not_held_by_the_waiting_time() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    let id = raw.id().to_string();
    let payload = tether_core::pairing::QrPayload::parse(&desk.generate_pairing_qr()).unwrap();
    // A failed proof is a rejection ...
    raw.send(Msg::PairRequest(pb::PairRequest {
        nonce: random_nonce().to_vec(),
        qr_proof: vec![3u8; 32],
        commitment: Vec::new(),
    }))
    .await;
    assert_eq!(raw.expect_reject().await, "mismatch");
    // ... after which a code request and another bad proof both wait ...
    raw.send_commitment(&random_nonce()).await;
    assert_eq!(raw.expect_reject().await, "rate");
    raw.send(Msg::PairRequest(pb::PairRequest {
        nonce: random_nonce().to_vec(),
        qr_proof: vec![4u8; 32],
        commitment: Vec::new(),
    }))
    .await;
    assert_eq!(raw.expect_reject().await, "rate");
    // ... but the right proof pairs.
    raw.send(Msg::PairRequest(pb::PairRequest {
        nonce: random_nonce().to_vec(),
        qr_proof: tether_core::pairing::qr_proof(&payload.secret, &id).to_vec(),
        commitment: Vec::new(),
    }))
    .await;
    match raw.recv().await {
        Got::Frame(Msg::PairResponse(r)) => assert!(r.qr_accepted),
        other => panic!("expected PairResponse, got {other:?}"),
    }
    raw.send(Msg::PairConfirm(pb::PairConfirm {})).await;
    wait_for(&mut ev, "paired", |e| {
        matches!(e, Event::PairingFinished { success: true, .. })
    })
    .await;
    desk.shutdown();
}

/// Sessions this device dialled itself are outside the cap as well: they are
/// not counted and a stranger's connections do not push them out.
#[tokio::test]
async fn dialled_session_is_not_counted_or_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    // The desk dials the phone; nobody pairs.
    connect(&desk, &phone).await;
    let mut peers = Vec::new();
    for n in 0..MAX_UNPAIRED_SESSIONS + 2 {
        peers.push(RawPeer::connect(&desk, &format!("127.0.6.{}", n + 1)).await);
    }
    peers.last_mut().unwrap().expect_alive_and_quiet().await;
    peers[0].expect_closed().await;
    peers[1].expect_closed().await;
    assert_stable(&desk, "dialled session up", SHORT, |c| {
        c.device(phone.self_id())
            .is_some_and(|d| d.connected && !d.paired)
    })
    .await;
    let unpaired = desk
        .devices()
        .iter()
        .filter(|d| d.connected && !d.paired)
        .count();
    assert_eq!(unpaired, MAX_UNPAIRED_SESSIONS + 1);
    // Pairing over the dialled session still works with the cap full.
    pair(&desk, &phone).await;
    desk.shutdown();
    phone.shutdown();
}

/// Somebody else answers at a paired device's address (a false discovery
/// record, or a reused address): the session we dialled is closed again, and
/// a dial by address, where no particular device is expected, still works.
#[tokio::test]
async fn dialled_session_with_the_wrong_device_is_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect(&desk, &phone).await;
    pair(&desk, &phone).await;
    let port = phone.listen_port();
    let phone_id = phone.self_id().to_string();
    phone.shutdown();
    wait_until(&desk, "phone gone", |c| {
        c.device(&phone_id).is_some_and(|d| !d.connected)
    })
    .await;

    // A stranger takes over the phone's address.
    let stranger = {
        let mut cfg = tether_core::CoreConfig::loopback(
            tether_core::Paths::with_root(&tmp.path().join("Stranger")),
            "Stranger",
        );
        cfg.port = port;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match tether_core::Core::start(cfg.clone()).await {
                Ok(c) => break c,
                Err(e) => {
                    assert!(tokio::time::Instant::now() < deadline, "port not free: {e}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    };
    let stranger_id = stranger.self_id().to_string();
    // The desk dials its paired phone (the phone said goodbye when it shut
    // down, so the redial is asked for), meets the stranger and hangs up.
    desk.connect(&phone_id).unwrap();
    wait_until(&stranger, "desk dialled the stranger", |c| {
        c.device(desk.self_id()).is_some()
    })
    .await;
    wait_until(&stranger, "desk hung up", |c| {
        c.device(desk.self_id()).is_some_and(|d| !d.connected)
    })
    .await;
    assert_stable(
        &desk,
        "no session with the stranger",
        Duration::from_secs(1),
        |c| {
            c.device(&stranger_id).is_none_or(|d| !d.connected)
                && c.device(&phone_id)
                    .is_some_and(|d| d.paired && !d.connected)
        },
    )
    .await;

    // Asked for by address, the same stranger gets a session that stays.
    desk.add_manual_address(&format!("127.0.0.1:{port}"))
        .await
        .unwrap();
    wait_until(&desk, "manual dial connected", |c| {
        c.device(&stranger_id).is_some_and(|d| d.connected)
    })
    .await;
    assert_stable(&desk, "manual session stays", SHORT, |c| {
        c.device(&stranger_id).is_some_and(|d| d.connected)
    })
    .await;
    desk.shutdown();
    stranger.shutdown();
}

/// Beacons with made-up ids cannot grow the device table: records for
/// devices nobody talks to are capped, the least recently seen go first, and
/// paired or connected devices are never dropped. Names are cleaned.
#[tokio::test]
async fn discovered_device_records_are_capped() {
    use prost::Message;
    use tether_core::limits::{MAX_IDLE_DEVICES, MAX_NAME_CHARS};

    let tmp = tempfile::tempdir().unwrap();
    // A free UDP port for the beacon listener.
    let beacon_port = {
        let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().port()
    };
    let desk = start_core_with(tmp.path(), "Desk", DeviceKind::Desktop, |c| {
        c.beacon_port = Some(beacon_port);
        // Listen only; do not broadcast on the real network from a test.
        c.discoverable = false;
    })
    .await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect(&desk, &phone).await;
    pair(&desk, &phone).await;
    let phone_id = phone.self_id().to_string();
    phone.shutdown();
    wait_until(&desk, "phone gone", |c| {
        c.device(&phone_id).is_some_and(|d| !d.connected)
    })
    .await;
    // An unpaired device with a session.
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    let raw_id = raw.id().to_string();

    let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let fake_id = |n: u32| format!("{:064x}", 0xbeac_0000_0000u64 + u64::from(n));
    let total = 300u32;
    for n in 0..total {
        let beacon = pb::Beacon {
            device_id: fake_id(n),
            name: format!("  evil\n\u{1b}[31m{n}\t{}  ", "x".repeat(200)),
            kind: DeviceKind::Phone.to_proto(),
            tcp_port: 7360,
            protocol_version: tether_core::proto::PROTOCOL_VERSION,
        };
        sock.send_to(&beacon.encode_to_vec(), ("127.0.0.1", beacon_port))
            .await
            .unwrap();
        // Let the listener keep up; a dropped datagram would not matter.
        if n % 16 == 15 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    let last = fake_id(total - 1);
    wait_until(&desk, "last beacon seen", |c| c.device(&last).is_some()).await;

    let devices = desk.devices();
    let fakes: Vec<_> = devices
        .iter()
        .filter(|d| d.id.starts_with("0000") && d.id.contains("beac"))
        .collect();
    assert!(
        fakes.len() <= MAX_IDLE_DEVICES,
        "{} idle records kept",
        fakes.len()
    );
    assert!(fakes.len() > MAX_IDLE_DEVICES / 2, "the cap is not a purge");
    assert!(desk.device(&fake_id(0)).is_none(), "the oldest went first");
    // The ones that matter are still there.
    assert!(desk.device(&phone_id).is_some_and(|d| d.paired));
    assert!(desk.device(&raw_id).is_some_and(|d| d.connected));
    raw.expect_alive_and_quiet().await;
    // Names: no control characters, bounded.
    for d in fakes {
        assert!(d.name.starts_with("evil[31m"), "{:?}", d.name);
        assert!(!d.name.chars().any(|c| c.is_control()), "{:?}", d.name);
        assert!(d.name.chars().count() <= MAX_NAME_CHARS);
    }
    desk.shutdown();
}

/// The name in `Hello` is cleaned the same way.
#[tokio::test]
async fn hello_name_is_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let identity = Identity::generate().unwrap();
    let id = identity.device_id().to_string();
    let mut raw = RawPeer::tls(&desk, "127.0.0.1", identity).await;
    raw.send(Msg::Hello(pb::Hello {
        device_id: id.clone(),
        name: format!("Nice\r\nphone\u{7}{}", "y".repeat(300)),
        kind: DeviceKind::Phone.to_proto(),
        protocol_version: tether_core::proto::PROTOCOL_VERSION,
        capabilities: vec!["pair.commit".into()],
        app_version: "test".into(),
    }))
    .await;
    assert!(matches!(raw.recv().await, Got::Frame(Msg::Hello(_))));
    wait_until(&desk, "session up", |c| {
        c.device(&id).is_some_and(|d| d.connected)
    })
    .await;
    let name = desk.device(&id).unwrap().name;
    assert!(name.starts_with("Nicephoney"), "{name:?}");
    assert_eq!(name.chars().count(), tether_core::limits::MAX_NAME_CHARS);
    desk.shutdown();
}
