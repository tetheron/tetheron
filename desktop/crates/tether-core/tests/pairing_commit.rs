// SPDX-License-Identifier: GPL-3.0-or-later
//! Code pairing commits before it reveals (ADR-0020): order of the frames,
//! what each side shows when, and what a peer that does not follow the
//! exchange gets. The other end is a hand-driven peer, so every frame on the
//! wire is checked or chosen here.

mod common;

use std::time::Duration;

use tether_core::pairing::{commitment, qr_proof, random_nonce, sas, QrPayload};
use tether_core::proto::v1::envelope::Msg;
use tether_core::proto::v1::{self as pb};
use tether_core::{DeviceKind, Error, Event, Identity, PairState};

use common::*;

const SHORT: Duration = Duration::from_millis(400);

async fn desk(tmp: &tempfile::TempDir) -> tether_core::Core {
    start_core(tmp.path(), "Desk", DeviceKind::Desktop).await
}

/// An identity whose device id sorts before (`smaller`) or after `than`.
fn identity_ordered(than: &str, smaller: bool) -> Identity {
    loop {
        let id = Identity::generate().unwrap();
        if (id.device_id() < than) == smaller {
            return id;
        }
    }
}

async fn wait_sas(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> (String, bool) {
    match wait_for(rx, "SAS", |e| matches!(e, Event::PairingSasReady { .. })).await {
        Event::PairingSasReady {
            sas,
            initiated_by_us,
            ..
        } => (sas, initiated_by_us),
        _ => unreachable!(),
    }
}

async fn wait_finished(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> (bool, String) {
    match wait_for(rx, "PairingFinished", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await
    {
        Event::PairingFinished {
            success, reason, ..
        } => (success, reason),
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn hello_announces_pair_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let raw = RawPeer::connect(&desk, "127.0.0.1").await;
    let hello = raw.peer_hello.clone().unwrap();
    assert!(hello.capabilities.iter().any(|c| c == "pair.commit"));
    desk.shutdown();
}

/// The core is the responder: it shows nothing until the reveal checks out,
/// ignores a `PairConfirm` that comes too early and a second `PairReveal`.
#[tokio::test]
async fn responder_shows_no_code_before_the_reveal() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    let id = raw.id().to_string();
    wait_until(&desk, "raw connected", |c| {
        c.device(&id).is_some_and(|d| d.connected)
    })
    .await;

    let nonce_i = random_nonce();
    raw.send_commitment(&nonce_i).await;
    let nonce_r = raw.expect_response().await;

    // Nothing to see yet: no event, no code, no "wants to pair" state.
    assert_no_event(&mut ev, "pairing event before the reveal", SHORT, |e| {
        matches!(
            e,
            Event::PairingSasReady { .. } | Event::PairingFinished { .. }
        )
    })
    .await;
    let d = desk.device(&id).unwrap();
    assert_eq!(d.pair_state, PairState::None);
    assert!(d.sas.is_none());
    assert!(
        desk.confirm_pair(&id).is_err(),
        "nothing to confirm before the reveal"
    );

    // A PairConfirm before the reveal is ignored: it must not count later.
    raw.send(Msg::PairConfirm(pb::PairConfirm {})).await;
    raw.expect_alive_and_quiet().await;

    raw.send_reveal(&nonce_i).await;
    let (shown, by_us) = wait_sas(&mut ev).await;
    assert!(!by_us);
    assert_eq!(shown, sas(&id, &nonce_i, desk.self_id(), &nonce_r));
    let d = desk.device(&id).unwrap();
    assert_eq!(d.pair_state, PairState::RequestedByPeer);
    assert_eq!(d.sas.as_deref(), Some(shown.as_str()));

    // A second reveal (with another nonce) changes nothing.
    raw.send_reveal(&random_nonce()).await;
    raw.expect_alive_and_quiet().await;
    assert_eq!(desk.device(&id).unwrap().sas.as_deref(), Some(&*shown));

    // The local user confirms. The early PairConfirm was dropped, so the
    // pairing is not complete until the peer confirms again.
    desk.confirm_pair(&id).unwrap();
    match raw.recv().await {
        Got::Frame(Msg::PairConfirm(_)) => {}
        other => panic!("expected PairConfirm, got {other:?}"),
    }
    assert_no_event(&mut ev, "pairing finished early", SHORT, |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await;
    assert!(!desk.device(&id).unwrap().paired);
    raw.send(Msg::PairConfirm(pb::PairConfirm {})).await;
    assert_eq!(wait_finished(&mut ev).await, (true, String::new()));
    assert!(desk.device(&id).unwrap().paired);
    desk.shutdown();
}

/// The core is the initiator: commitment first, nonce only after the
/// responder's, `PairConfirm` before `PairResponse` ignored.
#[tokio::test]
async fn initiator_commits_then_reveals() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    let id = raw.id().to_string();
    wait_until(&desk, "raw connected", |c| {
        c.device(&id).is_some_and(|d| d.connected)
    })
    .await;

    desk.request_pair(&id).await.unwrap();
    let committed = match raw.recv().await {
        Got::Frame(Msg::PairRequest(r)) => {
            assert!(r.nonce.is_empty(), "the nonce must stay secret");
            assert!(r.qr_proof.is_empty());
            assert_eq!(r.commitment.len(), 32);
            r.commitment
        }
        other => panic!("expected PairRequest, got {other:?}"),
    };
    assert_eq!(
        desk.device(&id).unwrap().pair_state,
        PairState::RequestedByUs
    );

    // Too early: ignored, and nothing is revealed because of it.
    raw.send(Msg::PairConfirm(pb::PairConfirm {})).await;
    raw.expect_alive_and_quiet().await;

    let nonce_r = random_nonce();
    raw.send(Msg::PairResponse(pb::PairResponse {
        nonce: nonce_r.to_vec(),
        qr_accepted: false,
    }))
    .await;
    let nonce_i = match raw.recv().await {
        Got::Frame(Msg::PairReveal(r)) => r.nonce,
        other => panic!("expected PairReveal, got {other:?}"),
    };
    assert_eq!(
        commitment(desk.self_id(), &nonce_i).to_vec(),
        committed,
        "the revealed nonce must open the commitment"
    );
    let (shown, by_us) = wait_sas(&mut ev).await;
    assert!(by_us);
    assert_eq!(shown, sas(desk.self_id(), &nonce_i, &id, &nonce_r));

    // A second PairResponse must not make the core reveal or recompute.
    raw.send(Msg::PairResponse(pb::PairResponse {
        nonce: random_nonce().to_vec(),
        qr_accepted: false,
    }))
    .await;
    raw.expect_alive_and_quiet().await;
    assert_eq!(desk.device(&id).unwrap().sas.as_deref(), Some(&*shown));

    raw.send(Msg::PairConfirm(pb::PairConfirm {})).await;
    desk.confirm_pair(&id).unwrap();
    assert_eq!(wait_finished(&mut ev).await, (true, String::new()));
    desk.shutdown();
}

#[tokio::test]
async fn wrong_reveal_is_a_mismatch_and_closes() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    let id = raw.id().to_string();
    raw.send_commitment(&random_nonce()).await;
    raw.expect_response().await;
    // Having seen the responder's nonce, try another one of our own.
    raw.send_reveal(&random_nonce()).await;
    assert_eq!(raw.expect_reject().await, "mismatch");
    raw.expect_closed().await;
    assert_eq!(wait_finished(&mut ev).await, (false, "mismatch".into()));
    let d = desk.device(&id).unwrap();
    assert!(!d.paired && d.sas.is_none());
    assert_eq!(d.pair_state, PairState::None);

    // It counted as a rejection: the next request from that address waits,
    // with no event.
    drop(raw);
    let mut again = RawPeer::connect(&desk, "127.0.0.1").await;
    again.send_commitment(&random_nonce()).await;
    assert_eq!(again.expect_reject().await, "rate");
    assert_no_event(&mut ev, "event during the waiting time", SHORT, |e| {
        matches!(
            e,
            Event::PairingSasReady { .. } | Event::PairingFinished { .. }
        )
    })
    .await;
    desk.shutdown();
}

#[tokio::test]
async fn reveal_of_a_wrong_length_is_a_mismatch() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    let nonce = random_nonce();
    raw.send_commitment(&nonce).await;
    raw.expect_response().await;
    raw.send_reveal(&nonce[..31]).await;
    assert_eq!(raw.expect_reject().await, "mismatch");
    raw.expect_closed().await;
    desk.shutdown();
}

/// Someone in the middle forwards the victim's commitment as its own. It
/// cannot open it: the commitment covers the victim's device id, so even the
/// victim's real nonce does not fit under the attacker's certificate.
#[tokio::test]
async fn a_replayed_commitment_cannot_be_opened() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let victim = Identity::generate().unwrap();
    let victim_nonce = random_nonce();
    let seen_on_the_wire = commitment(victim.device_id(), &victim_nonce).to_vec();

    let mut mitm = RawPeer::connect(&desk, "127.0.0.1").await;
    mitm.send(Msg::PairRequest(pb::PairRequest {
        nonce: Vec::new(),
        qr_proof: Vec::new(),
        commitment: seen_on_the_wire,
    }))
    .await;
    mitm.expect_response().await;
    // The victim revealed its nonce on the other leg; replay that too.
    mitm.send_reveal(&victim_nonce).await;
    assert_eq!(mitm.expect_reject().await, "mismatch");
    mitm.expect_closed().await;
    assert_eq!(wait_finished(&mut ev).await, (false, "mismatch".into()));
    assert!(!desk.device(mitm.id()).unwrap().paired);
    desk.shutdown();
}

/// What a version from before ADR-0020 sends: a bare nonce.
#[tokio::test]
async fn old_style_request_is_told_to_upgrade() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let mut raw = RawPeer::connect_as(&desk, "127.0.0.1", Identity::generate().unwrap(), &[]).await;
    let id = raw.id().to_string();
    raw.send(Msg::PairRequest(pb::PairRequest {
        nonce: random_nonce().to_vec(),
        qr_proof: Vec::new(),
        commitment: Vec::new(),
    }))
    .await;
    assert_eq!(raw.expect_reject().await, "upgrade");
    // The session stays, and the local user learns why nothing happened.
    raw.expect_alive_and_quiet().await;
    assert_eq!(wait_finished(&mut ev).await, (false, "upgrade".into()));
    let d = desk.device(&id).unwrap();
    assert!(d.sas.is_none());
    assert_eq!(d.pair_state, PairState::None);

    // A commitment of the wrong length is no commitment.
    raw.send(Msg::PairRequest(pb::PairRequest {
        nonce: Vec::new(),
        qr_proof: Vec::new(),
        commitment: vec![7u8; 31],
    }))
    .await;
    assert_eq!(raw.expect_reject().await, "upgrade");
    desk.shutdown();
}

#[tokio::test]
async fn initiator_refuses_a_peer_without_pair_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let mut raw = RawPeer::connect_as(
        &desk,
        "127.0.0.1",
        Identity::generate().unwrap(),
        &["battery"],
    )
    .await;
    let id = raw.id().to_string();
    wait_until(&desk, "raw connected", |c| {
        c.device(&id).is_some_and(|d| d.connected)
    })
    .await;
    let err = desk.request_pair(&id).await.unwrap_err();
    assert!(matches!(err, Error::PairingUpgradeRequired), "{err}");
    assert!(err.to_string().starts_with("upgrade:"), "{err}");
    assert_eq!(wait_finished(&mut ev).await, (false, "upgrade".into()));
    // Nothing was sent, and no attempt is left behind.
    raw.expect_alive_and_quiet().await;
    assert_eq!(desk.device(&id).unwrap().pair_state, PairState::None);
    assert!(desk.reject_pair(&id).is_err());
    desk.shutdown();
}

/// The same between two cores, one of them configured like an old version.
#[tokio::test]
async fn core_without_the_capability_is_not_asked() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let old = start_core_with(tmp.path(), "Old", DeviceKind::Phone, |c| {
        c.capabilities.retain(|c| c != "pair.commit")
    })
    .await;
    connect(&desk, &old).await;
    let mut eo = old.subscribe();
    assert!(matches!(
        desk.request_pair(old.self_id()).await,
        Err(Error::PairingUpgradeRequired)
    ));
    assert_no_event(&mut eo, "pairing event on the old side", SHORT, |e| {
        matches!(
            e,
            Event::PairingSasReady { .. } | Event::PairingFinished { .. }
        )
    })
    .await;
    desk.shutdown();
    old.shutdown();
}

/// QR pairing keeps the frames it had before ADR-0020, so an old phone (no
/// `pair.commit`, no commitment, no reveal) still pairs by scanning.
#[tokio::test]
async fn qr_pairing_with_the_old_frames() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let payload = QrPayload::parse(&desk.generate_pairing_qr()).unwrap();
    let mut raw = RawPeer::connect_as(&desk, "127.0.0.1", Identity::generate().unwrap(), &[]).await;
    let id = raw.id().to_string();
    raw.send(Msg::PairRequest(pb::PairRequest {
        nonce: random_nonce().to_vec(),
        qr_proof: qr_proof(&payload.secret, &id).to_vec(),
        commitment: Vec::new(),
    }))
    .await;
    match raw.recv().await {
        Got::Frame(Msg::PairResponse(r)) => {
            assert!(r.qr_accepted);
            assert_eq!(r.nonce.len(), 32);
        }
        other => panic!("expected PairResponse, got {other:?}"),
    }
    match raw.recv().await {
        Got::Frame(Msg::PairConfirm(_)) => {}
        other => panic!("expected PairConfirm, got {other:?}"),
    }
    raw.send(Msg::PairConfirm(pb::PairConfirm {})).await;
    let done = wait_for(&mut ev, "finished", |e| {
        matches!(
            e,
            Event::PairingFinished { .. } | Event::PairingSasReady { .. }
        )
    })
    .await;
    assert!(
        matches!(done, Event::PairingFinished { success: true, .. }),
        "{done:?}"
    );
    assert!(desk.device(&id).unwrap().paired);
    desk.shutdown();
}

/// A wrong QR proof is still `mismatch`, not `upgrade`, and the QR request
/// we send ourselves never turns into code pairing.
#[tokio::test]
async fn invalid_qr_proof_stays_a_mismatch() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let _ = desk.generate_pairing_qr();
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    raw.send(Msg::PairRequest(pb::PairRequest {
        nonce: random_nonce().to_vec(),
        qr_proof: vec![1u8; 32],
        commitment: Vec::new(),
    }))
    .await;
    assert_eq!(raw.expect_reject().await, "mismatch");

    // The core scans a code and the peer answers without accepting the proof.
    let mut ev = desk.subscribe();
    let mut other = RawPeer::connect(&desk, "127.0.0.2").await;
    let id = other.id().to_string();
    wait_until(&desk, "raw connected", |c| {
        c.device(&id).is_some_and(|d| d.connected)
    })
    .await;
    desk.request_pair_with_qr(&id, &[9u8; 16]).await.unwrap();
    match other.recv().await {
        Got::Frame(Msg::PairRequest(r)) => {
            assert_eq!(r.nonce.len(), 32);
            assert_eq!(r.qr_proof.len(), 32);
            assert!(r.commitment.is_empty());
        }
        other => panic!("expected PairRequest, got {other:?}"),
    }
    other
        .send(Msg::PairResponse(pb::PairResponse {
            nonce: random_nonce().to_vec(),
            qr_accepted: false,
        }))
        .await;
    assert_eq!(other.expect_reject().await, "mismatch");
    let done = wait_for(&mut ev, "finished", |e| {
        matches!(
            e,
            Event::PairingFinished { .. } | Event::PairingSasReady { .. }
        )
    })
    .await;
    assert!(
        matches!(&done, Event::PairingFinished { success: false, reason, .. } if reason == "mismatch"),
        "{done:?}"
    );
    desk.shutdown();
}

/// Both sides send `PairRequest` at once: the request of the smaller device
/// id stands and the other device answers as responder.
#[tokio::test]
async fn simultaneous_initiation_smaller_id_wins() {
    for raw_is_smaller in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let desk = desk(&tmp).await;
        let mut ev = desk.subscribe();
        let identity = identity_ordered(desk.self_id(), raw_is_smaller);
        let mut raw = RawPeer::connect_as(&desk, "127.0.0.1", identity, &["pair.commit"]).await;
        let id = raw.id().to_string();
        wait_until(&desk, "raw connected", |c| {
            c.device(&id).is_some_and(|d| d.connected)
        })
        .await;

        desk.request_pair(&id).await.unwrap();
        let desk_commitment = match raw.recv().await {
            Got::Frame(Msg::PairRequest(r)) => r.commitment,
            other => panic!("expected PairRequest, got {other:?}"),
        };
        // Our own request crosses it.
        let raw_nonce = random_nonce();
        raw.send_commitment(&raw_nonce).await;

        let expected = if raw_is_smaller {
            // Ours stands: the core drops its request and answers as responder.
            let nonce_r = raw.expect_response().await;
            raw.send_reveal(&raw_nonce).await;
            let (shown, by_us) = wait_sas(&mut ev).await;
            assert!(!by_us, "the core must act as responder");
            assert_eq!(shown, sas(&id, &raw_nonce, desk.self_id(), &nonce_r));
            shown
        } else {
            // The core's stands: ours is ignored, we answer as responder.
            raw.expect_alive_and_quiet().await;
            let nonce_r = random_nonce();
            raw.send(Msg::PairResponse(pb::PairResponse {
                nonce: nonce_r.to_vec(),
                qr_accepted: false,
            }))
            .await;
            let nonce_i = match raw.recv().await {
                Got::Frame(Msg::PairReveal(r)) => r.nonce,
                other => panic!("expected PairReveal, got {other:?}"),
            };
            assert_eq!(
                commitment(desk.self_id(), &nonce_i).to_vec(),
                desk_commitment
            );
            let (shown, by_us) = wait_sas(&mut ev).await;
            assert!(by_us, "the core must stay the initiator");
            assert_eq!(shown, sas(desk.self_id(), &nonce_i, &id, &nonce_r));
            shown
        };
        assert_eq!(expected.len(), 6);
        raw.send(Msg::PairConfirm(pb::PairConfirm {})).await;
        desk.confirm_pair(&id).unwrap();
        assert_eq!(wait_finished(&mut ev).await, (true, String::new()));
        assert!(desk.device(&id).unwrap().paired);
        desk.shutdown();
    }
}

/// Two cores asking each other at the same moment end up with one pairing
/// and the same code.
#[tokio::test]
async fn simultaneous_initiation_between_two_cores() {
    let tmp = tempfile::tempdir().unwrap();
    let a = start_core(tmp.path(), "A", DeviceKind::Desktop).await;
    let b = start_core(tmp.path(), "B", DeviceKind::Phone).await;
    connect(&a, &b).await;
    let mut ea = a.subscribe();
    let mut eb = b.subscribe();
    let (ra, rb) = tokio::join!(a.request_pair(b.self_id()), b.request_pair(a.self_id()));
    // Depending on timing the later call may find the pairing already running.
    assert!(ra.is_ok() || rb.is_ok(), "{ra:?} {rb:?}");
    let (sas_a, _) = wait_sas(&mut ea).await;
    let (sas_b, _) = wait_sas(&mut eb).await;
    assert_eq!(sas_a, sas_b);
    a.confirm_pair(b.self_id()).unwrap();
    b.confirm_pair(a.self_id()).unwrap();
    assert_eq!(wait_finished(&mut ea).await, (true, String::new()));
    assert_eq!(wait_finished(&mut eb).await, (true, String::new()));
    a.shutdown();
    b.shutdown();
}

/// Code pairing between two cores, started from either side.
#[tokio::test]
async fn code_pairing_both_directions() {
    for phone_initiates in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
        let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
        connect(&desk, &phone).await;
        let (init, resp) = if phone_initiates {
            (&phone, &desk)
        } else {
            (&desk, &phone)
        };
        let mut ei = init.subscribe();
        let mut er = resp.subscribe();
        init.request_pair(resp.self_id()).await.unwrap();
        let (sas_i, by_us_i) = wait_sas(&mut ei).await;
        let (sas_r, by_us_r) = wait_sas(&mut er).await;
        assert!(by_us_i && !by_us_r);
        assert_eq!(sas_i, sas_r);
        assert_eq!(
            init.device(resp.self_id()).unwrap().pair_state,
            PairState::Confirming
        );
        assert_eq!(
            resp.device(init.self_id()).unwrap().pair_state,
            PairState::RequestedByPeer
        );
        resp.confirm_pair(init.self_id()).unwrap();
        init.confirm_pair(resp.self_id()).unwrap();
        assert_eq!(wait_finished(&mut ei).await, (true, String::new()));
        assert_eq!(wait_finished(&mut er).await, (true, String::new()));
        assert!(desk.device(phone.self_id()).unwrap().paired);
        assert!(phone.device(desk.self_id()).unwrap().paired);
        desk.shutdown();
        phone.shutdown();
    }
}

/// A `PairReveal` nobody asked for is ignored and does not end the session.
#[tokio::test]
async fn reveal_without_a_request_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    raw.send_reveal(&random_nonce()).await;
    raw.expect_alive_and_quiet().await;
    assert!(desk.device(raw.id()).unwrap().sas.is_none());
    desk.shutdown();
}

/// `qr_accepted` means nothing to an initiator that sent no QR proof: a
/// responder that sets it does not get the confirmation for free.
#[tokio::test]
async fn qr_accepted_without_a_proof_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = desk(&tmp).await;
    let mut ev = desk.subscribe();
    let mut raw = RawPeer::connect(&desk, "127.0.0.1").await;
    let id = raw.id().to_string();
    wait_until(&desk, "raw connected", |c| {
        c.device(&id).is_some_and(|d| d.connected)
    })
    .await;
    desk.request_pair(&id).await.unwrap();
    assert!(matches!(raw.recv().await, Got::Frame(Msg::PairRequest(_))));
    raw.send(Msg::PairResponse(pb::PairResponse {
        nonce: random_nonce().to_vec(),
        qr_accepted: true,
    }))
    .await;
    // The code exchange goes on as usual: reveal, then the code on screen.
    assert!(matches!(raw.recv().await, Got::Frame(Msg::PairReveal(_))));
    let (_, by_us) = wait_sas(&mut ev).await;
    assert!(by_us);
    // No PairConfirm was sent on the user's behalf, and the peer's own
    // confirmation does not complete anything.
    raw.send(Msg::PairConfirm(pb::PairConfirm {})).await;
    raw.expect_alive_and_quiet().await;
    assert_no_event(&mut ev, "pairing finished without the user", SHORT, |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await;
    let d = desk.device(&id).unwrap();
    assert!(!d.paired);
    assert_eq!(d.pair_state, PairState::Confirming);
    desk.shutdown();
}

/// One-sided trust heals on the next connection. Pairing completes on each
/// side when its last `PairConfirm` arrives, so a lost connection can leave
/// one record. The side that has it sends a frame only a paired session may
/// carry right after `Hello`; the other answers `Unpair` and the record goes.
#[tokio::test]
async fn one_sided_pairing_heals_on_the_next_connection() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect(&phone, &desk).await;
    pair(&desk, &phone).await;
    let phone_id = phone.self_id().to_string();
    phone.shutdown();
    wait_until(&desk, "phone gone", |c| {
        c.device(&phone_id).is_some_and(|d| !d.connected)
    })
    .await;
    // The phone "never stored" the pairing: same identity, empty trust store.
    let phone_paths = tether_core::Paths::with_root(&tmp.path().join("Phone"));
    std::fs::remove_file(phone_paths.trusted_file()).unwrap();
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    assert_eq!(phone.self_id(), phone_id);
    assert!(desk.device(&phone_id).unwrap().paired);

    // No feature runs here and nobody sends anything by hand. (The desk
    // closes the session as soon as it learns, so do not wait for "connected".)
    phone
        .add_manual_address(&format!("127.0.0.1:{}", desk.listen_port()))
        .await
        .unwrap();
    wait_until(&desk, "desk dropped its record", |c| {
        c.device(&phone_id).is_some_and(|d| !d.paired)
    })
    .await;
    let desk_paths = tether_core::Paths::with_root(&tmp.path().join("Desk"));
    assert!(!tether_core::TrustStore::load(&desk_paths.trusted_file())
        .unwrap()
        .contains(&phone_id));
    assert_eq!(desk.device(&phone_id).unwrap().pair_state, PairState::None);
    assert!(!phone.device(desk.self_id()).unwrap().paired);

    // Both agree again, and can pair afresh.
    connect(&phone, &desk).await;
    pair(&phone, &desk).await;
    desk.shutdown();
    phone.shutdown();
}

/// On a session both sides trust, the frame is a `DeviceInfo` and changes
/// nothing else.
#[tokio::test]
async fn paired_session_starts_with_a_restricted_frame() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect(&desk, &phone).await;
    pair(&desk, &phone).await;
    // Reconnect: now the session is paired from its first frame.
    desk.disconnect(phone.self_id()).unwrap();
    wait_until(&phone, "disconnected", |c| {
        c.device(desk.self_id()).is_some_and(|d| !d.connected)
    })
    .await;
    desk.connect(phone.self_id()).unwrap();
    wait_until(&phone, "desk's DeviceInfo arrived", |c| {
        c.device(desk.self_id())
            .is_some_and(|d| d.connected && d.info.is_some())
    })
    .await;
    assert_stable(&desk, "still paired", SHORT, |c| {
        c.device(phone.self_id()).is_some_and(|d| d.paired)
    })
    .await;
    assert!(phone.device(desk.self_id()).unwrap().paired);
    desk.shutdown();
    phone.shutdown();
}
