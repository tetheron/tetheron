// SPDX-License-Identifier: GPL-3.0-or-later
//! `tether` — GTK4/libadwaita desktop app for the Tether daemon.
//!
//! ```text
//! tether                 open the window (talks to tetherd over the session bus)
//! tether --background    start hidden; tray icon only (used by the autostart entry)
//! tether --mock          run against an in-process fake daemon (feature `mock`)
//! tether --mirror <device id> [--screen-off]
//!                        open the phone-screen window of a device (in the
//!                        running app if there is one)
//! ```

mod application;
mod backend;
mod calls;
mod clipboard;
mod config;
mod dialogs;
mod enhance;
mod mirror;
mod models;
#[cfg(feature = "tray")]
mod tray;
mod util;
mod widgets;
mod window;

use std::sync::OnceLock;

use adw::prelude::*;
use gtk::{gio, glib};
use tracing_subscriber::EnvFilter;

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Multi-threaded tokio runtime shared by zbus and the tray. The GTK main
/// thread *enters* it so futures awaited from the GLib main context can use
/// tokio I/O and `tokio::spawn`.
fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("tether-tokio")
            .build()
            .expect("tokio runtime")
    })
}

fn main() -> glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("tether=info,tether_gtk=info,warn")),
        )
        .with_writer(std::io::stderr)
        .init();

    let _guard = runtime().enter();

    gio::resources_register_include!("tether.gresource").expect("embedded GResource");
    glib::set_application_name("Tether");
    glib::set_prgname(Some("tether"));

    let mock = std::env::args().skip(1).any(|a| a == "--mock");
    let app = application::TetherApplication::new(mock);
    app.run()
}
