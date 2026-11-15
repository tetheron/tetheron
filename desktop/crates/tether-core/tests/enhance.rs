// SPDX-License-Identifier: GPL-3.0-or-later
//! Core-level round trips of the Milestone 4.1 frames (`AdbLink`,
//! `AdbWifiState`, `AdbWifiRequest`; capability `enhance`) between two
//! in-process cores: events, paired-only sending and two-sided gating.

mod common;

use std::time::Duration;

use tether_core::proto::v1::envelope::Msg;
use tether_core::proto::v1::{self as pb};
use tether_core::{DeviceKind, Error, Event, PeerRequest};

use common::*;

fn wifi_state(on: bool) -> pb::AdbWifiState {
    pb::AdbWifiState {
        developer_options: true,
        usb_debugging: true,
        wireless_debugging: on,
        can_change: true,
    }
}

#[tokio::test]
async fn adb_link_wifi_state_and_request_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    assert!(desk.feature_active(phone.self_id(), "enhance"));
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    phone.send_adb_link(desk.self_id(), "tok-123").unwrap();
    match wait_for(&mut ed, "AdbLink", |e| matches!(e, Event::AdbLink { .. })).await {
        Event::AdbLink { device_id, token } => {
            assert_eq!(device_id, phone.self_id());
            assert_eq!(token, "tok-123");
        }
        _ => unreachable!(),
    }

    phone
        .send_adb_wifi_state(desk.self_id(), wifi_state(false))
        .unwrap();
    match wait_for(&mut ed, "AdbWifiState", |e| {
        matches!(e, Event::AdbWifiState { .. })
    })
    .await
    {
        Event::AdbWifiState { device_id, state } => {
            assert_eq!(device_id, phone.self_id());
            assert!(state.developer_options && state.usb_debugging && state.can_change);
            assert!(!state.wireless_debugging);
        }
        _ => unreachable!(),
    }

    desk.adb_wifi_request(phone.self_id(), true).unwrap();
    match wait_for(&mut ep, "AdbWifiRequest", |e| {
        matches!(
            e,
            Event::PeerRequest {
                request: PeerRequest::AdbWifi(_),
                ..
            }
        )
    })
    .await
    {
        Event::PeerRequest {
            device_id,
            request: PeerRequest::AdbWifi(r),
        } => {
            assert_eq!(device_id, desk.self_id());
            assert!(r.enable);
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn enhance_frames_need_a_paired_session() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect(&desk, &phone).await;
    let mut ed = desk.subscribe();

    // The typed helpers refuse on an unpaired session.
    assert!(matches!(
        phone.send_adb_link(desk.self_id(), "tok"),
        Err(Error::Pairing(_))
    ));
    assert!(matches!(
        desk.adb_wifi_request(phone.self_id(), true),
        Err(Error::Pairing(_))
    ));
    // A raw frame from an unpaired peer never becomes an event.
    phone
        .send(
            desk.self_id(),
            Msg::AdbLink(pb::AdbLink {
                token: "tok".into(),
            }),
        )
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(400);
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, ed.recv()).await {
        assert!(
            !matches!(ev, Event::AdbLink { .. } | Event::AdbWifiState { .. }),
            "unexpected {ev:?}"
        );
    }
}

#[tokio::test]
async fn enhance_is_gated_on_both_sides() {
    let tmp = tempfile::tempdir().unwrap();
    // The desktop does not announce `enhance`; the phone does.
    let desk = start_core_with(tmp.path(), "Desk", DeviceKind::Desktop, |c| {
        c.capabilities.retain(|x| x != "enhance");
    })
    .await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    assert!(!desk.feature_active(phone.self_id(), "enhance"));
    let mut ed = desk.subscribe();

    // Send side: the phone sees no `enhance` on the desktop.
    assert!(matches!(
        phone.send_adb_link(desk.self_id(), "tok"),
        Err(Error::Unsupported(c)) if c == "enhance"
    ));
    // Receive side: the desktop drops what the phone's capability allows.
    let mut ep = phone.subscribe();
    assert!(desk.adb_wifi_request(phone.self_id(), true).is_ok());
    let deadline = tokio::time::Instant::now() + Duration::from_millis(400);
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, ep.recv()).await {
        assert!(
            !matches!(
                ev,
                Event::PeerRequest {
                    request: PeerRequest::AdbWifi(_),
                    ..
                }
            ),
            "unexpected {ev:?}"
        );
    }
    drop(ed.try_recv());
}

#[tokio::test]
async fn app_list_round_trip_and_gating() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    assert!(desk.feature_active(phone.self_id(), "apps"));
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    desk.request_app_list(phone.self_id()).unwrap();
    wait_for(&mut ep, "AppListRequest", |e| {
        matches!(
            e,
            Event::PeerRequest {
                request: PeerRequest::AppList,
                ..
            }
        )
    })
    .await;
    phone
        .send_app_list(
            desk.self_id(),
            pb::AppList {
                apps: vec![pb::AppInfo {
                    package: "org.example.notes".into(),
                    label: "Notes".into(),
                    icon_hash: "ab".repeat(32),
                    system: false,
                    updated_ms: 5,
                }],
            },
        )
        .unwrap();
    match wait_for(&mut ed, "AppList", |e| matches!(e, Event::AppList { .. })).await {
        Event::AppList { device_id, list } => {
            assert_eq!(device_id, phone.self_id());
            assert_eq!(list.apps.len(), 1);
            assert_eq!(list.apps[0].label, "Notes");
            assert_eq!(list.apps[0].updated_ms, 5);
        }
        _ => unreachable!(),
    }
    phone.send_app_list_changed(desk.self_id()).unwrap();
    wait_for(&mut ed, "AppListChanged", |e| {
        matches!(e, Event::AppListChanged { .. })
    })
    .await;

    // A phone without `apps`: the desktop cannot ask.
    let old = start_core_with(tmp.path(), "Old", DeviceKind::Phone, |c| {
        c.capabilities.retain(|x| x != "apps");
    })
    .await;
    connect_and_pair(&desk, &old).await;
    assert!(!desk.feature_active(old.self_id(), "apps"));
    assert!(matches!(
        desk.request_app_list(old.self_id()),
        Err(Error::Unsupported(c)) if c == "apps"
    ));
}
