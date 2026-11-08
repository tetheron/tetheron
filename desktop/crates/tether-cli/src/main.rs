// SPDX-License-Identifier: GPL-3.0-or-later
//! `tether-cli` — command-line client for the Tether daemon over D-Bus.

#![forbid(unsafe_code)]

mod proxies;

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::time::Duration;

use anyhow::{anyhow, bail, Context};
use clap::{Parser, Subcommand};
use futures::StreamExt;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::Connection;

use proxies::{DaemonProxy, DeviceProxy};

/// `println!` that behaves like a normal Unix CLI when stdout is closed early
/// (e.g. piped into `head`): exit quietly instead of panicking on EPIPE.
macro_rules! out {
    ($($arg:tt)*) => {{
        let mut so = ::std::io::stdout().lock();
        if ::std::io::Write::write_fmt(&mut so, format_args!($($arg)*)).is_err()
            || ::std::io::Write::write_all(&mut so, b"\n").is_err()
        {
            ::std::process::exit(0);
        }
    }};
}

#[derive(Parser)]
#[command(
    name = "tether-cli",
    version,
    about = "Control the Tether daemon (tetherd)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List known devices.
    Devices,
    /// Stream daemon events until interrupted.
    Watch,
    /// Request pairing with a device, show the SAS and confirm interactively.
    Pair {
        /// Device id or unique prefix.
        id: String,
    },
    /// Confirm a pairing the phone initiated (shows the SAS first).
    Confirm {
        /// Device id or unique prefix.
        id: String,
    },
    /// Reject the pairing in progress.
    Reject {
        /// Device id or unique prefix.
        id: String,
    },
    /// Remove the pairing.
    Unpair {
        /// Device id or unique prefix.
        id: String,
    },
    /// Dial a device's known addresses now.
    Connect {
        /// Device id or unique prefix.
        id: String,
    },
    /// Print a pairing QR code (URI + terminal rendering).
    Qr {
        /// Swap light and dark modules (for light terminals).
        #[arg(long)]
        invert: bool,
    },
    /// Add a manual address (`host` or `host:port`) and dial it.
    Add {
        /// Address.
        address: String,
    },
    /// List a device's current notifications.
    Notifications {
        /// Device id or unique prefix.
        id: String,
    },
    /// Trigger a notification action (`-1` opens it on the phone).
    NotifyAct {
        /// Device id or unique prefix.
        id: String,
        /// Notification key.
        key: String,
        /// Action index, -1 for the content intent.
        #[arg(allow_hyphen_values = true)]
        index: i32,
        /// Reply text for remote-input actions.
        text: Option<String>,
    },
    /// Dismiss a notification on the phone.
    Dismiss {
        /// Device id or unique prefix.
        id: String,
        /// Notification key.
        key: String,
    },
    /// Show the daemon's own identity and settings.
    #[command(name = "self")]
    SelfInfo,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let conn = Connection::session()
        .await
        .context("connecting to the session bus")?;
    let daemon = DaemonProxy::new(&conn).await?;
    match cli.cmd {
        Cmd::Devices => devices(&conn, &daemon).await,
        Cmd::Watch => watch(&conn, &daemon).await,
        Cmd::Pair { id } => pair(&conn, &daemon, &id).await,
        Cmd::Confirm { id } => confirm(&conn, &daemon, &id).await,
        Cmd::Reject { id } => device(&conn, &daemon, &id)
            .await?
            .reject_pair()
            .await
            .map_err(into_anyhow),
        Cmd::Unpair { id } => device(&conn, &daemon, &id)
            .await?
            .unpair()
            .await
            .map_err(into_anyhow),
        Cmd::Connect { id } => device(&conn, &daemon, &id)
            .await?
            .connect()
            .await
            .map_err(into_anyhow),
        Cmd::Qr { invert } => qr(&daemon, invert).await,
        Cmd::Add { address } => daemon
            .add_manual_address(&address)
            .await
            .map_err(into_anyhow),
        Cmd::Notifications { id } => notifications(&conn, &daemon, &id).await,
        Cmd::NotifyAct {
            id,
            key,
            index,
            text,
        } => device(&conn, &daemon, &id)
            .await?
            .activate_notification(&key, index, text.as_deref().unwrap_or(""))
            .await
            .map_err(into_anyhow),
        Cmd::Dismiss { id, key } => device(&conn, &daemon, &id)
            .await?
            .dismiss_notification(&key)
            .await
            .map_err(into_anyhow),
        Cmd::SelfInfo => self_info(&daemon).await,
    }
}

fn into_anyhow(e: zbus::Error) -> anyhow::Error {
    match e {
        zbus::Error::MethodError(name, Some(msg), _) => anyhow!("{msg} ({name})"),
        zbus::Error::MethodError(name, None, _) => anyhow!("{name}"),
        other => anyhow!("{other}"),
    }
}

async fn all_devices(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
) -> anyhow::Result<Vec<(OwnedObjectPath, DeviceProxy<'static>)>> {
    let mut out = Vec::new();
    for path in daemon.list_devices().await.map_err(into_anyhow)? {
        let proxy = DeviceProxy::builder(conn)
            .path(path.clone())?
            .build()
            .await?;
        out.push((path, proxy));
    }
    Ok(out)
}

/// Resolve a device id prefix to its proxy.
async fn device(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    prefix: &str,
) -> anyhow::Result<DeviceProxy<'static>> {
    let prefix = prefix.trim().to_ascii_lowercase();
    if prefix.is_empty() {
        bail!("empty device id");
    }
    let mut matches = Vec::new();
    for (_, proxy) in all_devices(conn, daemon).await? {
        let id = proxy.id().await?;
        if id.starts_with(&prefix) {
            matches.push((id, proxy));
        }
    }
    match matches.len() {
        0 => bail!("no device matches {prefix:?} (see `tether-cli devices`)"),
        1 => Ok(matches.remove(0).1),
        _ => bail!(
            "ambiguous prefix {prefix:?}: {}",
            matches
                .iter()
                .map(|(id, _)| id[..12].to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

async fn devices(conn: &Connection, daemon: &DaemonProxy<'_>) -> anyhow::Result<()> {
    let list = all_devices(conn, daemon).await?;
    if list.is_empty() {
        out!("no devices known yet (run `tether-cli qr` or wait for discovery)");
        return Ok(());
    }
    out!(
        "{}",
        row([
            "ID",
            "NAME",
            "KIND",
            "PAIRED",
            "CONNECTED",
            "BATTERY",
            "STATE"
        ])
    );
    for (_, d) in list {
        let id = d.id().await?;
        let battery = match d.battery_level().await? {
            -1 => "-".to_string(),
            l => format!("{l}%{}", if d.battery_charging().await? { "+" } else { "" }),
        };
        let connected = if d.connected().await? {
            "yes"
        } else if d.reachable().await? {
            "reachable"
        } else {
            "no"
        };
        let name = truncate(&d.name().await?, 24);
        let paired = if d.paired().await? { "yes" } else { "no" };
        out!(
            "{}",
            row([
                &id[..12],
                &name,
                &d.kind().await?,
                paired,
                connected,
                &battery,
                &d.pair_state().await?
            ])
        );
    }
    Ok(())
}

fn row(cols: [&str; 7]) -> String {
    let widths = [12usize, 24, 8, 7, 10, 9, 0];
    let mut out = String::new();
    for (i, (c, w)) in cols.iter().zip(widths).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(c);
        for _ in c.chars().count()..w {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

async fn self_info(daemon: &DaemonProxy<'_>) -> anyhow::Result<()> {
    out!("id:                         {}", daemon.self_id().await?);
    out!("name:                       {}", daemon.self_name().await?);
    out!("version:                    {}", daemon.version().await?);
    out!(
        "discoverable:               {}",
        daemon.discoverable().await?
    );
    out!(
        "show desktop notifications: {}",
        daemon.show_desktop_notifications().await?
    );
    Ok(())
}

async fn qr(daemon: &DaemonProxy<'_>, invert: bool) -> anyhow::Result<()> {
    let uri = daemon.generate_pairing_qr().await.map_err(into_anyhow)?;
    out!("{uri}\n");
    let code = qrcode::QrCode::new(uri.as_bytes()).context("encoding QR")?;
    use qrcode::render::unicode::Dense1x2;
    let (dark, light) = if invert {
        (Dense1x2::Dark, Dense1x2::Light)
    } else {
        (Dense1x2::Light, Dense1x2::Dark)
    };
    let image = code
        .render::<Dense1x2>()
        .dark_color(dark)
        .light_color(light)
        .quiet_zone(true)
        .build();
    out!("{image}");
    out!("Scan with the Tether app within 5 minutes. (Use --invert on a light terminal.)");
    Ok(())
}

async fn notifications(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let list = d.get_notifications().await.map_err(into_anyhow)?;
    if list.is_empty() {
        out!("no notifications");
    }
    for n in list {
        print_notification(&n);
    }
    Ok(())
}

fn get_str(n: &HashMap<String, OwnedValue>, key: &str) -> String {
    n.get(key)
        .and_then(|v| <&str>::try_from(v).ok())
        .unwrap_or("")
        .to_string()
}

fn get_bool(n: &HashMap<String, OwnedValue>, key: &str) -> bool {
    n.get(key)
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}

fn print_notification(n: &HashMap<String, OwnedValue>) {
    out!(
        "[{}] {} — {}{}",
        get_str(n, "key"),
        get_str(n, "app_name"),
        get_str(n, "title"),
        if get_bool(n, "conversation") {
            " (conversation)"
        } else {
            ""
        }
    );
    let text = get_str(n, "text");
    if !text.is_empty() {
        out!("    {text}");
    }
    let icon = get_str(n, "icon_path");
    if !icon.is_empty() {
        out!("    icon: {icon}");
    }
    if let Some(actions) = n.get("actions") {
        if let Ok(list) = <Vec<(u32, String, bool, String)>>::try_from(actions.clone()) {
            for (index, title, remote_input, _) in list {
                out!(
                    "    action {index}: {title}{}",
                    if remote_input { " [reply]" } else { "" }
                );
            }
        }
    }
    if get_bool(n, "has_content_intent") {
        out!("    action -1: open on phone");
    }
}

fn ask_yes(prompt: &str) -> anyhow::Result<bool> {
    print!("{prompt} [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

/// Wait for the SAS to become available. Returns `None` if the pairing
/// completed without a SAS (QR fast path) or the device is already paired.
async fn wait_sas(d: &DeviceProxy<'_>) -> anyhow::Result<Option<String>> {
    let mut sas_changes = d.receive_pairing_sas_changed().await;
    let mut state_changes = d.receive_pair_state_changed().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut seen_active = false;
    loop {
        let (sas, state) = tokio::select! {
            s = sas_changes.next() => match s {
                Some(c) => (c.get().await?, d.pair_state().await?),
                None => bail!("daemon went away"),
            },
            s = state_changes.next() => match s {
                Some(c) => (d.pairing_sas().await?, c.get().await?),
                None => bail!("daemon went away"),
            },
            _ = tokio::time::sleep_until(deadline) => bail!("timed out waiting for the peer to answer"),
        };
        if !sas.is_empty() {
            return Ok(Some(sas));
        }
        match state.as_str() {
            "paired" => return Ok(None),
            "none" if seen_active => {
                bail!("pairing ended before a code was shown (rejected or timed out)")
            }
            "none" => {}
            _ => seen_active = true,
        }
    }
}

async fn wait_finished(
    d: &DeviceProxy<'_>,
    mut finished: proxies::PairingFinishedStream,
) -> anyhow::Result<()> {
    match tokio::time::timeout(Duration::from_secs(90), finished.next()).await {
        Ok(Some(sig)) => {
            let a = sig.args()?;
            if a.success {
                out!("paired with {}", d.name().await?);
                Ok(())
            } else {
                bail!("pairing failed: {}", a.reason)
            }
        }
        Ok(None) => bail!("daemon went away"),
        Err(_) => bail!("timed out waiting for the peer to confirm"),
    }
}

async fn pair(conn: &Connection, daemon: &DaemonProxy<'_>, id: &str) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    d.request_pair().await.map_err(into_anyhow)?;
    out!(
        "pairing requested with {}; waiting for the phone…",
        d.name().await?
    );
    match wait_sas(&d).await? {
        Some(sas) => confirm_with_sas(&d, &sas).await,
        None => {
            out!("paired with {}", d.name().await?);
            Ok(())
        }
    }
}

async fn confirm(conn: &Connection, daemon: &DaemonProxy<'_>, id: &str) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let sas = d.pairing_sas().await?;
    if sas.is_empty() {
        bail!(
            "no pairing in progress with {} (state {})",
            d.name().await?,
            d.pair_state().await?
        );
    }
    confirm_with_sas(&d, &sas).await
}

async fn confirm_with_sas(d: &DeviceProxy<'_>, sas: &str) -> anyhow::Result<()> {
    out!("\n  Pairing code: {}  {}\n", &sas[..3], &sas[3..]);
    out!("Make sure the same code is shown on {}.", d.name().await?);
    if ask_yes("Do the codes match?")? {
        let finished = d.receive_pairing_finished().await?;
        d.confirm_pair().await.map_err(into_anyhow)?;
        out!("confirmed; waiting for the phone…");
        wait_finished(d, finished).await
    } else {
        d.reject_pair().await.map_err(into_anyhow)?;
        out!("rejected");
        Ok(())
    }
}

async fn watch(conn: &Connection, daemon: &DaemonProxy<'_>) -> anyhow::Result<()> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(proxies::BUS_NAME)?
        .build();
    let mut stream = zbus::MessageStream::for_match_rule(rule, conn, Some(256)).await?;
    out!("watching {} (Ctrl-C to stop)", proxies::BUS_NAME);
    for (path, d) in all_devices(conn, daemon).await? {
        out!(
            "device {} {} paired={} connected={}",
            short(&path),
            d.name().await?,
            d.paired().await?,
            d.connected().await?
        );
    }
    while let Some(msg) = stream.next().await {
        let msg = match msg {
            Ok(m) => m,
            Err(e) => {
                eprintln!("stream error: {e}");
                continue;
            }
        };
        let header = msg.header();
        let path = header.path().map(|p| p.to_string()).unwrap_or_default();
        let member = header.member().map(|m| m.to_string()).unwrap_or_default();
        let iface = header
            .interface()
            .map(|i| i.to_string())
            .unwrap_or_default();
        let body = msg.body();
        let line = match (iface.as_str(), member.as_str()) {
            ("org.freedesktop.DBus.Properties", "PropertiesChanged") => {
                let (_, changed, _): (String, HashMap<String, Value<'_>>, Vec<String>) =
                    body.deserialize()?;
                let mut parts: Vec<String> = changed
                    .iter()
                    .map(|(k, v)| format!("{k}={}", fmt_value(v)))
                    .collect();
                parts.sort();
                format!("{} changed: {}", short_path(&path), parts.join(" "))
            }
            ("org.tether.Device1", "NotificationPosted") => {
                let (n,): (HashMap<String, OwnedValue>,) = body.deserialize()?;
                format!(
                    "{} notification: [{}] {} — {}: {}",
                    short_path(&path),
                    get_str(&n, "key"),
                    get_str(&n, "app_name"),
                    get_str(&n, "title"),
                    get_str(&n, "text")
                )
            }
            ("org.tether.Device1", "NotificationRemoved")
            | ("org.tether.Device1", "ReplyRequested") => {
                let (key,): (String,) = body.deserialize()?;
                format!("{} {member}: {key}", short_path(&path))
            }
            ("org.tether.Device1", "PairingFinished") => {
                let (ok, reason): (bool, String) = body.deserialize()?;
                format!(
                    "{} PairingFinished: success={ok} {reason}",
                    short_path(&path)
                )
            }
            ("org.tether.Daemon1", _) => {
                let (p,): (OwnedObjectPath,) = body.deserialize()?;
                format!("{member}: {}", short(&p))
            }
            _ => format!("{path} {iface}.{member}"),
        };
        out!("{line}");
    }
    Ok(())
}

fn fmt_value(v: &Value<'_>) -> String {
    match v {
        Value::Str(s) => format!("{:?}", s.as_str()),
        Value::Bool(b) => b.to_string(),
        Value::I32(i) => i.to_string(),
        Value::U64(u) => u.to_string(),
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(fmt_value).collect::<Vec<_>>().join(",")
        ),
        other => format!("{other:?}"),
    }
}

fn short(path: &OwnedObjectPath) -> String {
    short_path(path.as_str())
}

fn short_path(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((_, id)) if id.len() > 12 => id[..12].to_string(),
        _ => path.to_string(),
    }
}
