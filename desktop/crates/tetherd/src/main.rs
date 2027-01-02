// SPDX-License-Identifier: GPL-3.0-or-later
//! `tetherd` — the Tether daemon. Owns the phone connection and exposes
//! `org.tether.Daemon` on the session bus. See README.md for usage.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod adb;
mod battery;
mod bluetooth;
mod call_tracker;
mod config;
mod db;
mod dbus;
mod desktop_dnd;
mod features;
mod file_manager;
mod media_pause;
mod mpris;
mod notify;
mod notify_group;
mod phone_audio;
mod pipewire;
mod ringtone;
mod shell;
mod webcam;
mod webcam_setup;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use tether_core::{Core, CoreConfig, Paths};
use tokio::signal::unix::{signal, SignalKind};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use config::ConfigStore;
use dbus::{Bridge, Registry, BUS_NAME, DAEMON_PATH};
use features::{FeatureCtx, Features};

fn main() -> anyhow::Result<()> {
    // The language of the text shown to the user (notifications, D-Bus error
    // messages), from the environment of the user's systemd manager. Before
    // the runtime starts its threads: see `tether_i18n::init`.
    let locale_dir = tether_i18n::init(tether_i18n::Scope::Messages);
    // What `#[tokio::main]` expands to.
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the tokio runtime")?
        .block_on(run(locale_dir))
}

async fn run(locale_dir: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("tetherd {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    tracing::debug!(?locale_dir, "translations");

    let paths = Paths::from_env();
    let config = Arc::new(ConfigStore::load(&paths.config_file()).context("loading config")?);
    let cfg = config.get();
    // Debug instances next to an installed daemon: TETHER_BUS_NAME=org.tether.Debug
    // TETHER_PORT=7362 XDG_DATA_HOME=/tmp/tether-dbg ./target/debug/tetherd
    let bus_name = std::env::var("TETHER_BUS_NAME")
        .ok()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| BUS_NAME.to_string());
    let port = std::env::var("TETHER_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(cfg.port);
    // Port a phone that dialled us is assumed to listen on (streams dial back to
    // it); only a fake phone on a non-standard port needs this override.
    let peer_port = std::env::var("TETHER_PEER_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(tether_proto::DEFAULT_PORT);
    info!(
        "tetherd {} starting as {:?} (config {})",
        env!("CARGO_PKG_VERSION"),
        cfg.name,
        paths.config_file().display()
    );

    // BlueZ decides whether we announce `bluetooth` (docs/reference/protocol.md "Calls").
    let (bt_tx, bt_rx) = tokio::sync::mpsc::unbounded_channel();
    let bt = bluetooth::BtManager::start(bt_tx).await;

    let mut core_cfg = CoreConfig::new(paths.clone(), cfg.name.clone());
    if !bt.bluez_present() {
        core_cfg.capabilities.retain(|c| c != "bluetooth");
    }
    core_cfg.port = port;
    core_cfg.beacon_port = Some(port);
    core_cfg.discoverable = cfg.discoverable;
    core_cfg.manual_addresses = cfg.manual_addresses.clone();
    core_cfg.assume_peer_port = Some(peer_port);
    let core = Core::start(core_cfg).await.context("starting core")?;

    let registry = Arc::new(Registry::default());
    // "Send to <phone>" in the file manager's menu; the bridge writes the
    // entries once it knows the paired phones.
    let file_manager = Arc::new(file_manager::FileManagerEntries::from_process());
    let packages: dbus::KnownPackages = Default::default();
    let conn = zbus::connection::Builder::session()
        .build()
        .await
        .context("connecting to the session bus")?;

    let mirror = match notify::NotificationMirror::new(conn.clone(), core.clone()).await {
        Ok(m) => Some(m),
        Err(e) => {
            warn!("desktop notifications unavailable: {e}");
            None
        }
    };
    let features = Features::new(FeatureCtx {
        core: core.clone(),
        conn: conn.clone(),
        config: config.clone(),
        mirror: mirror.clone(),
        paths: paths.clone(),
        bt,
    });
    features.spawn_clipboard_poller();
    features.spawn_dnd_sync();
    features.spawn_update_check();
    features.spawn_bt_events(bt_rx);
    let (call_tx, call_rx) = tokio::sync::mpsc::unbounded_channel();
    if let Some(m) = &mirror {
        m.set_call_actions(call_tx);
    }
    features.spawn_call_actions(call_rx);
    // adb for the enhanced tier (ADR-0016); AdbState is known before the
    // D-Bus objects appear.
    features.enhance_init().await;
    // Likewise the state of the virtual camera (ADR-0019).
    features.webcam_init().await;

    conn.object_server()
        .at(
            DAEMON_PATH,
            dbus::daemon::DaemonIface::new(
                core.clone(),
                config.clone(),
                registry.clone(),
                features.clone(),
                file_manager.clone(),
            ),
        )
        .await
        .context("exporting daemon object")?;
    conn.request_name(bus_name.as_str())
        .await
        .with_context(|| format!("owning {bus_name} (is another tetherd running?)"))?;
    info!("D-Bus: owning {bus_name}");

    let bridge = Bridge::new(
        conn.clone(),
        core.clone(),
        config,
        registry,
        packages,
        mirror,
        features.clone(),
    )
    .with_file_manager(file_manager);
    let bridge_task = tokio::spawn(bridge.run());

    let mut sigterm = signal(SignalKind::terminate()).context("SIGTERM handler")?;
    let mut sigint = signal(SignalKind::interrupt()).context("SIGINT handler")?;
    tokio::select! {
        _ = sigterm.recv() => info!("SIGTERM received"),
        _ = sigint.recv() => info!("SIGINT received"),
    }

    info!("shutting down");
    features.webcam_shutdown();
    features.enhance_shutdown().await;
    core.shutdown();
    tokio::time::sleep(Duration::from_millis(300)).await;
    bridge_task.abort();
    drop(conn);
    Ok(())
}
