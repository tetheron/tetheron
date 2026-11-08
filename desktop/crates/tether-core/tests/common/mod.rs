// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared helpers for the in-process integration tests.
#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use tether_core::{Core, CoreConfig, DeviceKind, Event, Paths};
use tokio::sync::broadcast;

/// Start a loopback core under `root/<name>`.
pub async fn start_core(root: &Path, name: &str, kind: DeviceKind) -> Core {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    let mut cfg = CoreConfig::loopback(Paths::with_root(&root.join(name)), name);
    cfg.kind = kind;
    Core::start(cfg).await.expect("core starts")
}

/// Wait up to 10 s for an event matching `pred`, returning it.
pub async fn wait_for<F>(rx: &mut broadcast::Receiver<Event>, what: &str, mut pred: F) -> Event
where
    F: FnMut(&Event) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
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
