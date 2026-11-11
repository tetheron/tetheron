// SPDX-License-Identifier: GPL-3.0-or-later
//! Core-level round trips of the Milestone 3 frames (calls, call log,
//! Bluetooth identity) between two in-process cores, plus capability gating
//! in both directions.

mod common;

use std::time::Duration;

use tether_core::proto::v1::envelope::Msg;
use tether_core::proto::v1::{self as pb};
use tether_core::{DeviceKind, Error, Event, PeerRequest};

use common::*;

fn ringing_call(id: &str) -> pb::Call {
    pb::Call {
        id: id.into(),
        number: "+15550102000".into(),
        display_name: "Alice".into(),
        status: pb::CallStatus::Ringing as i32,
        direction: pb::CallDirection::Incoming as i32,
        start_ms: 1000,
        sub_id: 1,
        route: pb::AudioRoute::Phone as i32,
        ..Default::default()
    }
}

fn log_entry(id: u32, date_ms: u64, t: pb::CallLogType) -> pb::CallLogEntry {
    pb::CallLogEntry {
        id: id.to_string(),
        number: "+15550102000".into(),
        name: "Alice".into(),
        r#type: t as i32,
        date_ms,
        duration_s: 30,
        sub_id: 1,
        new: t == pb::CallLogType::Missed,
    }
}

/// Assert no event matching `pred` arrives within `dur`.
async fn assert_no_event<F>(
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
    dur: Duration,
    what: &str,
    mut pred: F,
) where
    F: FnMut(&Event) -> bool,
{
    let deadline = tokio::time::Instant::now() + dur;
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Err(_) => return,
            Ok(Ok(ev)) => assert!(!pred(&ev), "unexpected {what}: {ev:?}"),
            Ok(Err(_)) => return,
        }
    }
}

#[tokio::test]
async fn call_state_commands_and_results() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    assert!(desk.feature_active(phone.self_id(), "calls"));
    assert!(desk.feature_active(phone.self_id(), "calls.dial"));
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    // Ringing call pushed by the phone.
    phone
        .send_call_state(
            desk.self_id(),
            pb::CallState {
                calls: vec![ringing_call("c1")],
                can_control: true,
                can_dial: true,
            },
        )
        .unwrap();
    match wait_for(&mut ed, "CallState", |e| {
        matches!(e, Event::CallState { .. })
    })
    .await
    {
        Event::CallState { device_id, state } => {
            assert_eq!(device_id, phone.self_id());
            assert!(state.can_control && state.can_dial);
            assert_eq!(state.calls.len(), 1);
            assert_eq!(state.calls[0].status, pb::CallStatus::Ringing as i32);
        }
        _ => unreachable!(),
    }

    // Answer from the desktop; the phone answers with a result and the new state.
    desk.call_command(
        phone.self_id(),
        pb::CallCommand {
            request_id: "r1".into(),
            call_id: "c1".into(),
            action: pb::CallAction::Answer as i32,
            sub_id: -1,
            ..Default::default()
        },
    )
    .unwrap();
    match wait_for(&mut ep, "CallCommand", |e| {
        matches!(
            e,
            Event::PeerRequest {
                request: PeerRequest::CallCommand(_),
                ..
            }
        )
    })
    .await
    {
        Event::PeerRequest {
            request: PeerRequest::CallCommand(c),
            ..
        } => {
            assert_eq!(c.request_id, "r1");
            assert_eq!(c.call_id, "c1");
            assert_eq!(c.action, pb::CallAction::Answer as i32);
        }
        _ => unreachable!(),
    }
    phone
        .send(
            desk.self_id(),
            Msg::CallCommandResult(pb::CallCommandResult {
                request_id: "r1".into(),
                ok: true,
                error: String::new(),
            }),
        )
        .unwrap();
    let mut active = ringing_call("c1");
    active.status = pb::CallStatus::Active as i32;
    active.connected_ms = 2000;
    phone
        .send_call_state(
            desk.self_id(),
            pb::CallState {
                calls: vec![active],
                can_control: true,
                can_dial: true,
            },
        )
        .unwrap();
    match wait_for(&mut ed, "result", |e| {
        matches!(e, Event::CallCommandResult { .. })
    })
    .await
    {
        Event::CallCommandResult { result, .. } => {
            assert_eq!(result.request_id, "r1");
            assert!(result.ok);
        }
        _ => unreachable!(),
    }
    match wait_for(&mut ed, "active state", |e| {
        matches!(e, Event::CallState { .. })
    })
    .await
    {
        Event::CallState { state, .. } => {
            assert_eq!(state.calls[0].status, pb::CallStatus::Active as i32)
        }
        _ => unreachable!(),
    }

    // Dial needs calls.dial, which both announce here.
    desk.call_command(
        phone.self_id(),
        pb::CallCommand {
            request_id: "r2".into(),
            action: pb::CallAction::Dial as i32,
            number: "+15550103000".into(),
            sub_id: 2,
            ..Default::default()
        },
    )
    .unwrap();
    wait_for(&mut ep, "dial", |e| {
        matches!(e, Event::PeerRequest { request: PeerRequest::CallCommand(c), .. }
            if c.action == pb::CallAction::Dial as i32 && c.number == "+15550103000" && c.sub_id == 2)
    })
    .await;
}

#[tokio::test]
async fn call_log_requests_and_pushes() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    desk.request_call_log(
        phone.self_id(),
        pb::CallLogRequest {
            request_id: "log1".into(),
            since_ms: 0,
            before_ms: 5000,
            limit: 10_000,
        },
    )
    .unwrap();
    match wait_for(&mut ep, "CallLogRequest", |e| {
        matches!(
            e,
            Event::PeerRequest {
                request: PeerRequest::CallLog(_),
                ..
            }
        )
    })
    .await
    {
        Event::PeerRequest {
            request: PeerRequest::CallLog(r),
            ..
        } => {
            assert_eq!(r.request_id, "log1");
            assert_eq!(r.before_ms, 5000);
            assert_eq!(r.limit, 500, "limit is clamped to the protocol maximum");
        }
        _ => unreachable!(),
    }
    phone
        .send(
            desk.self_id(),
            Msg::CallLog(pb::CallLog {
                request_id: "log1".into(),
                entries: vec![
                    log_entry(3, 5000, pb::CallLogType::Incoming),
                    log_entry(2, 4000, pb::CallLogType::Outgoing),
                ],
                more: true,
            }),
        )
        .unwrap();
    match wait_for(&mut ed, "CallLog", |e| matches!(e, Event::CallLog { .. })).await {
        Event::CallLog { log, .. } => {
            assert_eq!(log.request_id, "log1");
            assert_eq!(log.entries.len(), 2);
            assert!(log.more);
        }
        _ => unreachable!(),
    }

    phone
        .send(
            desk.self_id(),
            Msg::CallLogChanged(pb::CallLogChanged {
                added: vec![log_entry(4, 6000, pb::CallLogType::Missed)],
            }),
        )
        .unwrap();
    match wait_for(&mut ed, "CallLogChanged", |e| {
        matches!(e, Event::CallLogChanged { .. })
    })
    .await
    {
        Event::CallLogChanged { changed, .. } => {
            assert_eq!(changed.added.len(), 1);
            assert!(changed.added[0].new);
            assert_eq!(changed.added[0].r#type, pb::CallLogType::Missed as i32);
        }
        _ => unreachable!(),
    }

    // Bluetooth identity both ways and a BtRequest.
    desk.send_bt_identity(
        phone.self_id(),
        pb::BtIdentity {
            mac: "AA:BB:CC:DD:EE:FF".into(),
            name: "Desk".into(),
            enabled: true,
            bonded_to_peer: false,
            hfp_connected: false,
        },
    )
    .unwrap();
    wait_for(
        &mut ep,
        "desk BtIdentity",
        |e| matches!(e, Event::BtIdentity { identity, .. } if identity.mac == "AA:BB:CC:DD:EE:FF"),
    )
    .await;
    phone
        .send_bt_identity(
            desk.self_id(),
            pb::BtIdentity {
                name: "Phone".into(),
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
    wait_for(&mut ed, "phone BtIdentity", |e| {
        matches!(e, Event::BtIdentity { identity, .. } if identity.name == "Phone" && identity.mac.is_empty())
    })
    .await;
    desk.bt_request(phone.self_id(), pb::bt_request::Kind::Pair)
        .unwrap();
    wait_for(&mut ep, "BtRequest", |e| {
        matches!(e, Event::PeerRequest { request: PeerRequest::Bt(r), .. }
            if r.kind == pb::bt_request::Kind::Pair as i32)
    })
    .await;
}

#[tokio::test]
async fn call_capabilities_are_gated_per_session() {
    let tmp = tempfile::tempdir().unwrap();
    // The phone has calls but neither calls.dial nor calllog; the desktop has no
    // bluetooth (as when BlueZ is missing).
    let desk = start_core_with(tmp.path(), "Desk", DeviceKind::Desktop, |c| {
        c.capabilities.retain(|x| x != "bluetooth");
    })
    .await;
    let phone = start_core_with(tmp.path(), "Phone", DeviceKind::Phone, |c| {
        c.capabilities
            .retain(|x| x != "calls.dial" && x != "calllog" && x != "calls");
    })
    .await;
    connect_and_pair(&desk, &phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    assert!(!desk.feature_active(phone.self_id(), "calls"));
    assert!(!desk.feature_active(phone.self_id(), "bluetooth"));
    assert!(!phone.feature_active(desk.self_id(), "bluetooth"));

    // Send side: the peer did not announce the capability.
    let dial = pb::CallCommand {
        request_id: "d".into(),
        action: pb::CallAction::Dial as i32,
        number: "123".into(),
        ..Default::default()
    };
    assert!(matches!(
        desk.call_command(phone.self_id(), dial),
        Err(Error::Unsupported(c)) if c == "calls.dial"
    ));
    assert!(matches!(
        desk.call_command(
            phone.self_id(),
            pb::CallCommand {
                request_id: "a".into(),
                call_id: "c".into(),
                action: pb::CallAction::Answer as i32,
                ..Default::default()
            }
        ),
        Err(Error::Unsupported(c)) if c == "calls"
    ));
    assert!(matches!(
        desk.request_call_log(phone.self_id(), pb::CallLogRequest::default()),
        Err(Error::Unsupported(c)) if c == "calllog"
    ));
    assert!(matches!(
        phone.send_bt_identity(desk.self_id(), pb::BtIdentity::default()),
        Err(Error::Unsupported(c)) if c == "bluetooth"
    ));

    // Receive side: the phone sends CallState although it did not announce
    // `calls` (the desktop did, so its send gate lets it through); the
    // desktop drops it because the feature is not shared.
    phone
        .send_call_state(
            desk.self_id(),
            pb::CallState {
                calls: vec![ringing_call("x")],
                can_control: true,
                can_dial: false,
            },
        )
        .unwrap();
    // The desktop sends BtIdentity (the phone announced bluetooth); the phone
    // drops it because the desktop did not.
    desk.send_bt_identity(phone.self_id(), pb::BtIdentity::default())
        .unwrap();
    assert_no_event(&mut ed, Duration::from_millis(600), "CallState", |e| {
        matches!(e, Event::CallState { .. })
    })
    .await;
    assert_no_event(&mut ep, Duration::from_millis(200), "BtIdentity", |e| {
        matches!(e, Event::BtIdentity { .. })
    })
    .await;
    // The session is still healthy.
    assert!(desk.device(phone.self_id()).is_some_and(|d| d.connected));
}
