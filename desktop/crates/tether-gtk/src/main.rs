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
//! tether --app <device id> <package>
//!                        open one phone app in its own window (likewise)
//! ```

mod application;
mod apps;
mod backend;
mod calls;
mod clipboard;
mod config;
mod dialogs;
mod enhance;
mod i18n;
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
    // First, while this is the only thread. GTK sets the same locale again
    // when it starts, and its own text (file dialogs, shortcuts) follows it.
    let locale_dir = i18n::init();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("tether=info,tether_gtk=info,warn")),
        )
        .with_writer(std::io::stderr)
        .init();
    tracing::debug!(?locale_dir, "translations");

    let _guard = runtime().enter();

    gio::resources_register_include!("tether.gresource").expect("embedded GResource");
    glib::set_application_name("Tetheron");
    glib::set_prgname(Some("tether"));

    let mut args: Vec<String> = std::env::args().collect();
    let mock = args.iter().skip(1).any(|a| a == "--mock");
    // `--app <device> <package>` takes two values, which GLib's option
    // parser cannot express: take it out first.
    let launch = match apps::take_app_launch(&mut args) {
        Ok(launch) => launch,
        Err(usage) => {
            eprintln!("tether: {usage}");
            return glib::ExitCode::from(2);
        }
    };
    let app = application::TetherApplication::new(mock, launch);
    app.run_with_args(&args)
}
