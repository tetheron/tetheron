// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared helpers for the in-process integration tests.
#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use tether_core::{Core, CoreConfig, DeviceKind, Event, Paths};
use tokio::sync::broadcast;

/// Start a loopback core under `root/<name>`.
pub async fn start_core(root: &Path, name: &str, kind: DeviceKind) -> Core {
    start_core_with(root, name, kind, |_| {}).await
}

/// Start a loopback core under `root/<name>` after tweaking its config.
pub async fn start_core_with<F>(root: &Path, name: &str, kind: DeviceKind, tweak: F) -> Core
where
    F: FnOnce(&mut CoreConfig),
{
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    let mut cfg = CoreConfig::loopback(Paths::with_root(&root.join(name)), name);
    cfg.kind = kind;
    tweak(&mut cfg);
    Core::start(cfg).await.expect("core starts")
}

/// Wait up to 10 s for an event matching `pred`, returning it.
pub async fn wait_for<F>(rx: &mut broadcast::Receiver<Event>, what: &str, mut pred: F) -> Event
where
    F: FnMut(&Event) -> bool,
{
    wait_for_within(rx, what, Duration::from_secs(10), &mut pred).await
}

/// Wait up to `within` for an event matching `pred`, returning it.
pub async fn wait_for_within<F>(
    rx: &mut broadcast::Receiver<Event>,
    what: &str,
    within: Duration,
    mut pred: F,
) -> Event
where
    F: FnMut(&Event) -> bool,
{
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let ev = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
            .unwrap_or_else(|e| panic!("event bus closed waiting for {what}: {e}"));
        if pred(&ev) {
            return ev;
        }
    }
}

/// Wait until `cond(core)` holds (polling), up to 10 s.
pub async fn wait_until<F>(core: &Core, what: &str, mut cond: F)
where
    F: FnMut(&Core) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !cond(core) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting until {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Connect `a` to `b` via a manual address and wait until both see each other connected.
pub async fn connect(a: &Core, b: &Core) {
    let addr = format!("127.0.0.1:{}", b.listen_port());
    a.add_manual_address(&addr)
        .await
        .expect("manual address accepted");
    wait_until(a, "a connected to b", |c| {
        c.device(b.self_id()).is_some_and(|d| d.connected)
    })
    .await;
    wait_until(b, "b connected to a", |c| {
        c.device(a.self_id()).is_some_and(|d| d.connected)
    })
    .await;
}

/// Like [`connect`], but also makes `b` learn `a`'s listen address (loopback
/// cores have no `assume_peer_port`), so streams can be dialled both ways.
pub async fn connect_both(a: &Core, b: &Core) {
    connect(a, b).await;
    let addr: std::net::SocketAddr = format!("127.0.0.1:{}", a.listen_port()).parse().unwrap();
    b.add_manual_address(&addr.to_string()).await.unwrap();
    wait_until(b, "b knows a's address", |c| {
        c.device(a.self_id())
            .is_some_and(|d| d.addrs.contains(&addr))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    wait_until(a, "a still connected to b", |c| {
        c.device(b.self_id()).is_some_and(|d| d.connected)
    })
    .await;
    wait_until(b, "b still connected to a", |c| {
        c.device(a.self_id()).is_some_and(|d| d.connected)
    })
    .await;
}

/// SAS-pair two connected cores (`a` initiates), confirming on both sides.
pub async fn pair(a: &Core, b: &Core) {
    let mut ea = a.subscribe();
    let mut eb = b.subscribe();
    a.request_pair(b.self_id()).await.expect("request_pair");
    let sas_a = match wait_for(&mut ea, "a SAS", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await
    {
        Event::PairingSasReady { sas, .. } => sas,
        _ => unreachable!(),
    };
    let sas_b = match wait_for(&mut eb, "b SAS", |e| {
        matches!(e, Event::PairingSasReady { .. })
    })
    .await
    {
        Event::PairingSasReady { sas, .. } => sas,
        _ => unreachable!(),
    };
    assert_eq!(sas_a, sas_b, "SAS must match on both sides");
    b.confirm_pair(a.self_id()).unwrap();
    a.confirm_pair(b.self_id()).unwrap();
    for (rx, what) in [(&mut ea, "a paired"), (&mut eb, "b paired")] {
        match wait_for(rx, what, |e| matches!(e, Event::PairingFinished { .. })).await {
            Event::PairingFinished {
                success, reason, ..
            } => assert!(success, "{what}: {reason}"),
            _ => unreachable!(),
        }
    }
    wait_until(a, "a paired+connected", |c| {
        c.device(b.self_id())
            .is_some_and(|d| d.paired && d.connected)
    })
    .await;
    wait_until(b, "b paired+connected", |c| {
        c.device(a.self_id())
            .is_some_and(|d| d.paired && d.connected)
    })
    .await;
}

/// Connect both ways and pair; the usual starting point of a feature test.
pub async fn connect_and_pair(a: &Core, b: &Core) {
    connect_both(a, b).await;
    pair(a, b).await;
}

/// Assert that `cond(core)` stays true for `dur` (polling every 50 ms).
pub async fn assert_stable<F>(core: &Core, what: &str, dur: Duration, mut cond: F)
where
    F: FnMut(&Core) -> bool,
{
    let deadline = tokio::time::Instant::now() + dur;
    while tokio::time::Instant::now() < deadline {
        assert!(cond(core), "{what} did not hold");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
