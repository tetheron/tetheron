// SPDX-License-Identifier: GPL-3.0-or-later
//! `tether-cli` — command-line client for the Tether daemon over D-Bus.

#![forbid(unsafe_code)]

mod proxies;

use std::collections::HashMap;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::time::Duration;

use anyhow::{anyhow, bail, Context};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use futures::StreamExt;
use zbus::Connection;
use zbus::{OwnedObjectPath, Variant};

use proxies::{DaemonProxy, DeviceProxy, Dict};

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
    about = "Control the Tetheron daemon (tetherd)",
    after_help = "Device ids may be abbreviated to a unique prefix. Set TETHER_BUS_NAME to talk to a debug daemon."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

/// The shells `completions` writes a script for.
#[derive(Clone, Copy, Debug, ValueEnum)]
enum CompletionShell {
    Bash,
    Zsh,
    Fish,
}

// The daemon treats unknown kinds as "all". Reject typos before selecting files.
const MEDIA_KINDS: [&str; 4] = ["all", "image", "video", "screenshot"];

#[derive(Subcommand)]
enum Cmd {
    /// Print the tab completion script for a shell. Needs no daemon.
    Completions {
        /// Shell to write the script for.
        shell: CompletionShell,
    },
    /// List known devices.
    Devices,
    /// Stream daemon events until interrupted.
    Watch,
    /// Request pairing with a device, show the code and confirm. Pairing
    /// by QR code (`tether-cli qr`) is the preferred way.
    Pair {
        /// Device id or unique prefix.
        id: String,
        /// Confirm the code without asking (for scripts).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Confirm a pairing the phone initiated (shows the SAS first).
    Confirm {
        /// Device id or unique prefix.
        id: String,
        /// Confirm the code without asking (for scripts).
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Reject the pairing in progress, or decline a ringing call (when no
    /// pairing is in progress or a call id is given).
    #[command(visible_alias = "decline")]
    Reject {
        /// Device id or unique prefix.
        id: String,
        /// Call id (default: the ringing call).
        call_id: Option<String>,
    },
    /// Remove the pairing.
    Unpair {
        /// Device id or unique prefix.
        id: String,
    },
    /// Dial a device's known addresses now (clears a hold).
    Connect {
        /// Device id or unique prefix.
        id: String,
    },
    /// Disconnect and hold (no automatic reconnect until `connect`).
    Disconnect {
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
    /// Ask GitHub now whether a newer Tetheron exists.
    Update,
    /// Read or change a daemon setting (download-dir, auto-accept-files, clipboard-sync, dnd-sync, message-notifications, group-notifications-by-app, file-manager-entries, name, discoverable, desktop-notifications, call-audio-on-pc, call-ringtone, pause-media-on-call, update-check).
    Config {
        /// Setting name.
        key: String,
        /// New value (omit to read).
        value: Option<String>,
    },
    /// List conversations (newest first).
    Conversations {
        /// Device id or unique prefix.
        id: String,
        /// Maximum number of threads (0 = all).
        #[arg(long, default_value_t = 50)]
        limit: u32,
        /// Ask the phone for the thread list again first.
        #[arg(long)]
        refresh: bool,
    },
    /// List messages of a thread (newest first).
    Messages {
        /// Device id or unique prefix.
        id: String,
        /// Thread id (see `conversations`).
        thread: String,
        /// Maximum number of messages.
        #[arg(long, default_value_t = 50)]
        limit: u32,
        /// Mark the thread read afterwards.
        #[arg(long)]
        mark_read: bool,
    },
    /// Search message bodies.
    Search {
        /// Device id or unique prefix.
        id: String,
        /// Text to look for.
        query: String,
        /// Maximum results.
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Send an SMS (or MMS with --attach / several --to) and wait for the result.
    Send {
        /// Device id or unique prefix.
        id: String,
        /// Recipient phone number.
        address: String,
        /// Message text (several words are joined with spaces).
        text: Vec<String>,
        /// Extra recipients (makes it a group MMS).
        #[arg(long = "to")]
        extra: Vec<String>,
        /// Attach a file (repeatable; makes it an MMS).
        #[arg(long)]
        attach: Vec<String>,
        /// SIM subscription id, see `status` (-1 = the SIM the conversation
        /// used last, else the phone's default).
        #[arg(long, default_value_t = -1, allow_hyphen_values = true)]
        sim: i32,
        /// Return right after queueing.
        #[arg(long)]
        no_wait: bool,
    },
    /// Fetch an MMS attachment into the daemon cache and print its path.
    Attachment {
        /// Device id or unique prefix.
        id: String,
        /// `part_id` from `messages`.
        part_id: String,
    },
    /// List cached contacts.
    Contacts {
        /// Device id or unique prefix.
        id: String,
        /// Ask the phone for changes first.
        #[arg(long)]
        refresh: bool,
        /// Look up one phone number or email instead of listing.
        #[arg(long)]
        lookup: Option<String>,
    },
    /// Show media sessions, or send a command to the active one.
    Media {
        /// Device id or unique prefix.
        id: String,
        /// play | pause | toggle | next | prev | stop | seek <ms>
        action: Option<String>,
        /// Position for `seek` (milliseconds).
        position_ms: Option<u64>,
    },
    /// Show volumes, or set one stream (music|ring|call|notification|alarm).
    Volume {
        /// Device id or unique prefix.
        id: String,
        /// Stream name.
        stream: Option<String>,
        /// New level.
        level: Option<u32>,
    },
    /// Show or set do-not-disturb (all|priority|alarms|none).
    Dnd {
        /// Device id or unique prefix.
        id: String,
        /// New filter.
        filter: Option<String>,
    },
    /// Ring the phone (or `stop`).
    Ring {
        /// Device id or unique prefix.
        id: String,
        /// `stop` to end ringing.
        stop: Option<String>,
    },
    /// Clipboard: `send <text>` to the phone, or `get` the last text from it.
    Clipboard {
        /// Device id or unique prefix.
        id: String,
        /// `send` or `get`.
        action: String,
        /// Text for `send` (several words are joined with spaces).
        text: Vec<String>,
    },
    /// Show connectivity (SIMs, Wi-Fi, airplane mode).
    Status {
        /// Device id or unique prefix.
        id: String,
    },
    /// Send files to the phone and follow the transfer.
    SendFile {
        /// Device id or unique prefix.
        id: String,
        /// Files to send.
        paths: Vec<String>,
        /// Return right after offering.
        #[arg(long)]
        no_wait: bool,
        /// For use without a terminal (the file manager's "Send to" entry):
        /// the daemon shows a desktop notification when nothing can be sent
        /// and when the transfer ends. Returns right after offering; folders
        /// are left out.
        #[arg(long)]
        notify: bool,
    },
    /// List transfers (active and recent).
    Transfers {
        /// Device id or unique prefix.
        id: String,
    },
    /// Cancel a transfer.
    CancelTransfer {
        /// Device id or unique prefix.
        id: String,
        /// Transfer id.
        transfer_id: String,
    },
    /// Answer a pending file offer (when AutoAcceptFiles is off).
    AcceptFile {
        /// Device id or unique prefix.
        id: String,
        /// Transfer id from the FileOffered signal.
        transfer_id: String,
        /// Reject instead of accepting.
        #[arg(long)]
        reject: bool,
    },
    /// List gallery items (all|image|video|screenshot), querying the phone when needed.
    Photos {
        /// Device id or unique prefix.
        id: String,
        /// Kind filter.
        #[arg(default_value = "all", value_parser = MEDIA_KINDS)]
        kind: String,
        /// Maximum items.
        #[arg(long, default_value_t = 50)]
        limit: u32,
        /// Album filter.
        #[arg(long, default_value = "")]
        album: String,
    },
    /// List album names in the index.
    Albums {
        /// Device id or unique prefix.
        id: String,
    },
    /// Fetch a thumbnail and print its path.
    Thumb {
        /// Device id or unique prefix.
        id: String,
        /// Media item id.
        media_id: String,
        /// Longest edge in pixels.
        #[arg(long, default_value_t = 256)]
        size: u32,
    },
    /// Download an original into the daemon cache and print its path.
    Fetch {
        /// Device id or unique prefix.
        id: String,
        /// Media item id.
        media_id: String,
    },
    /// Save originals into a directory: the given items, or everything
    /// that matches --album / --kind / --since (or --all). Existing files
    /// are never overwritten (`name (2).jpg`). Ctrl-C stops the save.
    SavePhotos {
        /// Device id or unique prefix.
        id: String,
        /// Media item ids (see `photos`); omit to select with the options.
        media_ids: Vec<String>,
        /// Directory to save into (created when missing).
        #[arg(long = "to")]
        to: String,
        /// Only this album.
        #[arg(long, default_value = "")]
        album: String,
        /// Only this kind: all | image | video | screenshot.
        #[arg(long, default_value = "all", value_parser = MEDIA_KINDS)]
        kind: String,
        /// Only items from this day on (YYYY-MM-DD, UTC) or Unix time in ms.
        #[arg(long, value_parser = parse_since)]
        since: Option<u64>,
        /// At most this many items, newest first (0 = no limit).
        #[arg(long, default_value_t = 0)]
        limit: u32,
        /// Save the whole gallery (needed when no id and no filter is given).
        #[arg(long)]
        all: bool,
    },
    /// Delete gallery items on the phone.
    DeletePhoto {
        /// Device id or unique prefix.
        id: String,
        /// Media item ids.
        media_ids: Vec<String>,
    },
    /// Show current calls, audio routing and Bluetooth state.
    Calls {
        /// Device id or unique prefix.
        id: String,
    },
    /// Answer the ringing call.
    Answer {
        /// Device id or unique prefix.
        id: String,
        /// Call id (default: the ringing call).
        call_id: Option<String>,
    },
    /// End a call.
    Hangup {
        /// Device id or unique prefix.
        id: String,
        /// Call id (default: the current call).
        call_id: Option<String>,
    },
    /// Stop the ringing on the phone and the PC.
    Silence {
        /// Device id or unique prefix.
        id: String,
        /// Call id (default: the ringing call).
        call_id: Option<String>,
    },
    /// Place a call from the phone.
    Dial {
        /// Device id or unique prefix.
        id: String,
        /// Number to call.
        number: String,
        /// SIM subscription id, see `status` (-1 = the phone's default).
        #[arg(long, default_value_t = -1, allow_hyphen_values = true)]
        sim: i32,
    },
    /// Mute or unmute the phone's microphone during a call.
    Mute {
        /// Device id or unique prefix.
        id: String,
        /// `on` or `off`.
        state: String,
        /// Call id (default: the current call).
        #[arg(long = "call", default_value = "")]
        call_id: String,
    },
    /// Move call audio: pc | phone | speaker.
    Audio {
        /// Device id or unique prefix.
        id: String,
        /// Target.
        target: String,
        /// Call id (default: the current call).
        #[arg(long = "call", default_value = "")]
        call_id: String,
    },
    /// Show the call log (newest first).
    Calllog {
        /// Device id or unique prefix.
        id: String,
        /// Only missed calls.
        #[arg(long)]
        missed: bool,
        /// Maximum entries.
        #[arg(long, default_value_t = 30)]
        limit: u32,
        /// Mark missed calls seen afterwards.
        #[arg(long)]
        seen: bool,
    },
    /// Bluetooth: status | pair | connect | disconnect.
    Bt {
        /// Device id or unique prefix.
        id: String,
        /// Action (default: status).
        #[arg(default_value = "status")]
        action: String,
    },
    /// Enhanced tier (adb): status | setup | pair | code <code> | grants [apply] | restart | rearm.
    Enhance {
        /// Device id or unique prefix.
        id: String,
        /// Action (default: status).
        #[arg(default_value = "status")]
        action: String,
        /// The 6-digit code for `code`, or `apply` for `grants`.
        arg: Option<String>,
        /// Swap light and dark modules of the pairing QR (for light terminals).
        #[arg(long)]
        invert: bool,
    },
    /// List the phone's launchable apps.
    Apps {
        /// Device id or unique prefix.
        id: String,
        /// Include preinstalled (system) apps.
        #[arg(long)]
        system: bool,
    },
    /// Open a phone app in its own window (starts the Tether app).
    App {
        /// Device id or unique prefix.
        id: String,
        /// Android package name (see `apps`).
        package: String,
    },
    /// Play the phone's audio on this PC: show the state, or switch it on|off.
    PhoneAudio {
        /// Device id or unique prefix.
        id: String,
        /// `on` or `off` (omit to show the state).
        state: Option<String>,
    },
    /// Phone as webcam: status | on | off | cameras | camera <front|back|id> |
    /// rotate <0|90|180|270> | flip <on|off> | torch <on|off> | zoom <x>.
    Webcam {
        /// Device id or unique prefix.
        id: String,
        /// Action (default: status).
        #[arg(default_value = "status")]
        action: String,
        /// Variant for camera, rotate, flip, torch and zoom.
        arg: Option<String>,
    },
    /// The PC's virtual camera: status | load | persist | remove (asks for an
    /// administrator password).
    WebcamSetup {
        /// Action (default: status).
        #[arg(default_value = "status")]
        action: String,
    },
    /// Open the phone's screen in a window (starts the Tether app).
    Mirror {
        /// Device id or unique prefix.
        id: String,
        /// Switch the phone's screen off while mirroring.
        #[arg(long)]
        screen_off: bool,
    },
}

/// Timeout for waits on daemon signals.
const WAIT: Duration = Duration::from_secs(65);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Cmd::Completions { shell } = cli.cmd {
        print_completions(shell);
        return Ok(());
    }
    let conn = Connection::session()
        .await
        .context("connecting to the session bus")?;
    let daemon = daemon_proxy(&conn).await?;
    match cli.cmd {
        Cmd::Completions { .. } => unreachable!("handled before the daemon is needed"),
        Cmd::Devices => devices(&conn, &daemon).await,
        Cmd::Watch => watch(&conn, &daemon).await,
        Cmd::Pair { id, yes } => pair(&conn, &daemon, &id, yes).await,
        Cmd::Confirm { id, yes } => confirm(&conn, &daemon, &id, yes).await,
        Cmd::Reject { id, call_id } => {
            let d = device(&conn, &daemon, &id).await?;
            let pairing = matches!(
                d.pair_state().await?.as_str(),
                "requested_by_us" | "requested_by_peer" | "confirming"
            );
            let ringing = d
                .calls()
                .await
                .unwrap_or_default()
                .iter()
                .any(|c| get_str(c, "status") == "ringing");
            if call_id.is_some() || (ringing && !pairing) {
                call_action(&conn, &daemon, &id, "reject", call_id.as_deref()).await
            } else {
                d.reject_pair().await.map_err(into_anyhow)
            }
        }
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
        Cmd::Disconnect { id } => {
            let d = device(&conn, &daemon, &id).await?;
            d.disconnect().await.map_err(into_anyhow)?;
            out!("disconnected; held until `tether-cli connect`");
            Ok(())
        }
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
        Cmd::Update => {
            let newer = daemon.check_for_updates().await.map_err(into_anyhow)?;
            if newer.is_empty() {
                out!("Tetheron {} is the latest release", daemon.version().await?);
            } else {
                out!(
                    "Tetheron {newer} is available: {}",
                    daemon.update_url().await?
                );
            }
            Ok(())
        }
        Cmd::Config { key, value } => config(&daemon, &key, value.as_deref()).await,
        Cmd::Conversations { id, limit, refresh } => {
            conversations(&conn, &daemon, &id, limit, refresh).await
        }
        Cmd::Messages {
            id,
            thread,
            limit,
            mark_read,
        } => messages(&conn, &daemon, &id, &thread, limit, mark_read).await,
        Cmd::Search { id, query, limit } => {
            let d = device(&conn, &daemon, &id).await?;
            for m in d
                .search_messages(&query, limit)
                .await
                .map_err(into_anyhow)?
            {
                print_message(&m, true);
            }
            Ok(())
        }
        Cmd::Send {
            id,
            address,
            text,
            extra,
            attach,
            sim,
            no_wait,
        } => {
            send(
                &conn,
                &daemon,
                &id,
                address,
                extra,
                text.join(" "),
                attach,
                sim,
                !no_wait,
            )
            .await
        }
        Cmd::Attachment { id, part_id } => attachment(&conn, &daemon, &id, &part_id).await,
        Cmd::Contacts {
            id,
            refresh,
            lookup,
        } => contacts(&conn, &daemon, &id, refresh, lookup.as_deref()).await,
        Cmd::Media {
            id,
            action,
            position_ms,
        } => media(&conn, &daemon, &id, action.as_deref(), position_ms).await,
        Cmd::Volume { id, stream, level } => {
            volume(&conn, &daemon, &id, stream.as_deref(), level).await
        }
        Cmd::Dnd { id, filter } => dnd(&conn, &daemon, &id, filter.as_deref()).await,
        Cmd::Ring { id, stop } => {
            let d = device(&conn, &daemon, &id).await?;
            let start = !matches!(stop.as_deref(), Some("stop") | Some("off"));
            d.ring_phone(start).await.map_err(into_anyhow)?;
            out!(
                "{}",
                if start {
                    "ringing (60 s max)"
                } else {
                    "stopped"
                }
            );
            Ok(())
        }
        Cmd::Clipboard { id, action, text } => {
            clipboard(&conn, &daemon, &id, &action, text.join(" ")).await
        }
        Cmd::Status { id } => status(&conn, &daemon, &id).await,
        Cmd::SendFile {
            id,
            paths,
            no_wait,
            notify,
        } => {
            if notify {
                send_file_notified(&conn, &daemon, &id, paths).await
            } else {
                send_file(&conn, &daemon, &id, paths, !no_wait).await
            }
        }
        Cmd::Transfers { id } => {
            let d = device(&conn, &daemon, &id).await?;
            let list = d.get_transfers().await.map_err(into_anyhow)?;
            if list.is_empty() {
                out!("no transfers");
            }
            for t in list {
                print_transfer(&t);
            }
            Ok(())
        }
        Cmd::CancelTransfer { id, transfer_id } => device(&conn, &daemon, &id)
            .await?
            .cancel_transfer(&transfer_id)
            .await
            .map_err(into_anyhow),
        Cmd::AcceptFile {
            id,
            transfer_id,
            reject,
        } => {
            let d = device(&conn, &daemon, &id).await?;
            let path = d.inner().path().to_owned();
            daemon
                .accept_file_offer(&path, &transfer_id, !reject)
                .await
                .map_err(into_anyhow)
        }
        Cmd::Photos {
            id,
            kind,
            limit,
            album,
        } => photos(&conn, &daemon, &id, &kind, limit, &album).await,
        Cmd::Albums { id } => {
            let d = device(&conn, &daemon, &id).await?;
            for a in d.get_albums().await.map_err(into_anyhow)? {
                out!("{a}");
            }
            Ok(())
        }
        Cmd::Thumb { id, media_id, size } => thumb(&conn, &daemon, &id, &media_id, size).await,
        Cmd::Fetch { id, media_id } => fetch(&conn, &daemon, &id, &media_id).await,
        Cmd::SavePhotos {
            id,
            media_ids,
            to,
            album,
            kind,
            since,
            limit,
            all,
        } => {
            let select = PhotoSelection {
                album,
                kind,
                since_ms: since,
                limit,
                all,
            };
            save_photos(&conn, &daemon, &id, media_ids, &to, select).await
        }
        Cmd::DeletePhoto { id, media_ids } => delete_photo(&conn, &daemon, &id, media_ids).await,
        Cmd::Calls { id } => calls(&conn, &daemon, &id).await,
        Cmd::Answer { id, call_id } => {
            call_action(&conn, &daemon, &id, "answer", call_id.as_deref()).await
        }
        Cmd::Hangup { id, call_id } => {
            call_action(&conn, &daemon, &id, "hangup", call_id.as_deref()).await
        }
        Cmd::Silence { id, call_id } => {
            call_action(&conn, &daemon, &id, "silence", call_id.as_deref()).await
        }
        Cmd::Dial { id, number, sim } => dial(&conn, &daemon, &id, &number, sim).await,
        Cmd::Mute { id, state, call_id } => {
            let d = device(&conn, &daemon, &id).await?;
            d.set_call_muted(&call_id, parse_bool(&state)?)
                .await
                .map_err(into_anyhow)
        }
        Cmd::Audio {
            id,
            target,
            call_id,
        } => {
            let d = device(&conn, &daemon, &id).await?;
            d.set_call_audio(&call_id, &target)
                .await
                .map_err(into_anyhow)?;
            tokio::time::sleep(Duration::from_millis(500)).await;
            out!("call audio: {}", d.call_audio().await?);
            Ok(())
        }
        Cmd::Calllog {
            id,
            missed,
            limit,
            seen,
        } => calllog(&conn, &daemon, &id, missed, limit, seen).await,
        Cmd::Bt { id, action } => bt(&conn, &daemon, &id, &action).await,
        Cmd::Enhance {
            id,
            action,
            arg,
            invert,
        } => enhance(&conn, &daemon, &id, &action, arg.as_deref(), invert).await,
        Cmd::Mirror { id, screen_off } => mirror(&conn, &daemon, &id, screen_off).await,
        Cmd::Apps { id, system } => apps(&conn, &daemon, &id, system).await,
        Cmd::App { id, package } => app(&conn, &daemon, &id, &package).await,
        Cmd::PhoneAudio { id, state } => phone_audio(&conn, &daemon, &id, state.as_deref()).await,
        Cmd::Webcam { id, action, arg } => {
            webcam(&conn, &daemon, &id, &action, arg.as_deref()).await
        }
        Cmd::WebcamSetup { action } => webcam_setup(&daemon, &action).await,
    }
}

fn bus_name() -> String {
    std::env::var("TETHER_BUS_NAME")
        .ok()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| proxies::BUS_NAME.to_string())
}

async fn daemon_proxy(conn: &Connection) -> anyhow::Result<DaemonProxy<'static>> {
    Ok(DaemonProxy::builder(conn)
        .destination(bus_name())
        .build()
        .await?)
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
            .destination(bus_name())
            .path(path.clone())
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
                .map(|(id, _)| id.get(..12).unwrap_or(id).to_string())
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
        } else if d.held().await? {
            "held"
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
                id.get(..12).unwrap_or(&id),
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
    out!(
        "download dir:               {}",
        daemon.download_dir().await?
    );
    out!(
        "auto accept files:          {}",
        daemon.auto_accept_files().await?
    );
    out!(
        "clipboard sync:             {}",
        daemon.clipboard_sync().await?
    );
    let dnd_desktop = daemon.dnd_sync_desktop().await?;
    out!(
        "dnd sync:                   {} ({})",
        daemon.dnd_sync().await?,
        if dnd_desktop.is_empty() {
            "no desktop switch found"
        } else {
            dnd_desktop.as_str()
        }
    );
    out!(
        "message notifications:      {}",
        daemon.message_notifications().await?
    );
    out!(
        "group notifications by app: {}",
        daemon.group_notifications_by_app().await?
    );
    out!(
        "file manager entries:       {}",
        daemon.file_manager_entries().await?
    );
    out!(
        "call audio on pc:           {}",
        daemon.call_audio_on_pc().await?
    );
    out!(
        "call ringtone:              {}",
        daemon.call_ringtone().await?
    );
    out!(
        "pause media on call:        {}",
        daemon.pause_media_on_call().await?
    );
    out!(
        "installed as:               {}",
        daemon.install_kind().await?
    );
    let available = daemon.update_available().await?;
    out!(
        "update check:               {}{}",
        daemon.update_check().await?,
        if available.is_empty() {
            String::new()
        } else {
            format!(
                " ({available} is available: {})",
                daemon.update_url().await?
            )
        }
    );
    Ok(())
}

fn parse_bool(v: &str) -> anyhow::Result<bool> {
    match v.to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Ok(true),
        "0" | "false" | "off" | "no" => Ok(false),
        _ => bail!("expected true/false, got {v:?}"),
    }
}

async fn config(daemon: &DaemonProxy<'_>, key: &str, value: Option<&str>) -> anyhow::Result<()> {
    match (key, value) {
        ("download-dir", None) => out!("{}", daemon.download_dir().await?),
        ("download-dir", Some(v)) => daemon.set_download_dir(v).await.map_err(into_anyhow)?,
        ("auto-accept-files", None) => out!("{}", daemon.auto_accept_files().await?),
        ("auto-accept-files", Some(v)) => daemon
            .set_auto_accept_files(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        ("clipboard-sync", None) => out!("{}", daemon.clipboard_sync().await?),
        ("clipboard-sync", Some(v)) => daemon.set_clipboard_sync(v).await.map_err(into_anyhow)?,
        ("dnd-sync", None) => out!("{}", daemon.dnd_sync().await?),
        ("dnd-sync", Some(v)) => daemon
            .set_dnd_sync(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        ("message-notifications", None) => out!("{}", daemon.message_notifications().await?),
        ("message-notifications", Some(v)) => daemon
            .set_message_notifications(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        ("group-notifications-by-app", None) => {
            out!("{}", daemon.group_notifications_by_app().await?)
        }
        ("group-notifications-by-app", Some(v)) => daemon
            .set_group_notifications_by_app(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        ("file-manager-entries", None) => out!("{}", daemon.file_manager_entries().await?),
        ("file-manager-entries", Some(v)) => daemon
            .set_file_manager_entries(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        ("name", None) => out!("{}", daemon.self_name().await?),
        ("name", Some(v)) => daemon.set_self_name(v).await.map_err(into_anyhow)?,
        ("discoverable", None) => out!("{}", daemon.discoverable().await?),
        ("discoverable", Some(v)) => daemon
            .set_discoverable(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        ("desktop-notifications", None) => out!("{}", daemon.show_desktop_notifications().await?),
        ("desktop-notifications", Some(v)) => daemon
            .set_show_desktop_notifications(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        ("call-audio-on-pc", None) => out!("{}", daemon.call_audio_on_pc().await?),
        ("call-audio-on-pc", Some(v)) => daemon
            .set_call_audio_on_pc(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        ("call-ringtone", None) => out!("{}", daemon.call_ringtone().await?),
        ("call-ringtone", Some(v)) => daemon
            .set_call_ringtone(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        ("pause-media-on-call", None) => out!("{}", daemon.pause_media_on_call().await?),
        ("pause-media-on-call", Some(v)) => daemon
            .set_pause_media_on_call(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        ("update-check", None) => out!("{}", daemon.update_check().await?),
        ("update-check", Some(v)) => daemon
            .set_update_check(parse_bool(v)?)
            .await
            .map_err(into_anyhow)?,
        _ => bail!(
            "unknown setting {key:?}; one of download-dir, auto-accept-files, clipboard-sync, dnd-sync, message-notifications, group-notifications-by-app, file-manager-entries, name, discoverable, desktop-notifications, call-audio-on-pc, call-ringtone, pause-media-on-call, update-check"
        ),
    }
    Ok(())
}

/// Render `text` as a QR code for the terminal.
fn terminal_qr(text: &str, invert: bool) -> anyhow::Result<String> {
    // `map_err` and not `context`: the error type of qrcode 0.15 is not a
    // `std::error::Error` with the features this crate enables.
    let code =
        qrcode::QrCode::new(text.as_bytes()).map_err(|e| anyhow::anyhow!("encoding QR: {e:?}"))?;
    use qrcode::render::unicode::Dense1x2;
    let (dark, light) = if invert {
        (Dense1x2::Dark, Dense1x2::Light)
    } else {
        (Dense1x2::Light, Dense1x2::Dark)
    };
    Ok(code
        .render::<Dense1x2>()
        .dark_color(dark)
        .light_color(light)
        .quiet_zone(true)
        .build())
}

async fn qr(daemon: &DaemonProxy<'_>, invert: bool) -> anyhow::Result<()> {
    let uri = daemon.generate_pairing_qr().await.map_err(into_anyhow)?;
    out!("{uri}\n");
    let image = terminal_qr(&uri, invert)?;
    out!("{image}");
    out!("Scan with the Tetheron app within 5 minutes. (Use --invert on a light terminal.)");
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

fn get_str(n: &Dict, key: &str) -> String {
    n.get(key)
        .and_then(|v| <&str>::try_from(v).ok())
        .unwrap_or("")
        .to_string()
}

fn get_bool(n: &Dict, key: &str) -> bool {
    n.get(key)
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}

fn get_u64(n: &Dict, key: &str) -> u64 {
    match n.get(key) {
        Some(v) => u64::try_from(v)
            .ok()
            .or_else(|| u32::try_from(v).ok().map(u64::from))
            .or_else(|| i32::try_from(v).ok().map(|i| i.max(0) as u64))
            .unwrap_or(0),
        None => 0,
    }
}

fn get_i32(n: &Dict, key: &str) -> i32 {
    n.get(key).and_then(|v| i32::try_from(v).ok()).unwrap_or(0)
}

fn get_strs(n: &Dict, key: &str) -> Vec<String> {
    n.get(key)
        .and_then(|v| <Vec<String>>::try_from(v.clone()).ok())
        .unwrap_or_default()
}

fn get_dicts(n: &Dict, key: &str) -> Vec<Dict> {
    n.get(key)
        .and_then(|v| <Vec<Dict>>::try_from(v.clone()).ok())
        .unwrap_or_default()
}

fn fmt_time(ms: u64) -> String {
    if ms == 0 {
        return "-".into();
    }
    let secs = (ms / 1000) as i64;
    // Civil date from days since epoch (Howard Hinnant's algorithm), local time not needed for a CLI.
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60
    )
}

fn print_notification(n: &Dict) {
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
    print!("{prompt} [y/N] (Enter = N, reject) ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

/// What a `PairingFinished` reason means and what to do about it.
fn pairing_failure(reason: &str) -> String {
    const QR: &str = "Pairing by QR code is the preferred way: run `tether-cli qr` and scan it with the Tetheron app on the phone.";
    let what = match reason {
        "user" => "the pairing was rejected on one of the devices".to_string(),
        "timeout" => "nobody confirmed the code in time".to_string(),
        "mismatch" => {
            "the devices did not agree on the code; start again, and do not confirm a code that differs".to_string()
        }
        "busy" => "the other device is busy with another pairing; try again in a moment".to_string(),
        "disconnected" => "the connection was lost during pairing".to_string(),
        "upgrade" => {
            "the other device runs a version that is too old for pairing by code; update Tetheron on it, or pair by QR code".to_string()
        }
        "rate" => {
            "too many pairing attempts; wait a minute before the next one (pairing by QR code is not limited this way)".to_string()
        }
        "" => "no reason given".to_string(),
        other => other.to_string(),
    };
    format!("pairing failed: {what}\n{QR}")
}

/// Wait for the SAS to become available. Returns `None` if the pairing
/// completed without a SAS (QR fast path) or the device is already paired.
async fn wait_sas(
    d: &DeviceProxy<'_>,
    finished: &mut proxies::PairingFinishedStream,
) -> anyhow::Result<Option<String>> {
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
            f = finished.next() => match f {
                Some(sig) => {
                    let a = sig.args()?;
                    if a.success {
                        return Ok(None);
                    }
                    bail!("{}", pairing_failure(&a.reason));
                }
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
                // The reason follows in `PairingFinished`.
                if let Ok(Some(sig)) =
                    tokio::time::timeout(Duration::from_secs(2), finished.next()).await
                {
                    let a = sig.args()?;
                    if !a.success {
                        bail!("{}", pairing_failure(&a.reason));
                    }
                    return Ok(None);
                }
                bail!("{}", pairing_failure(""))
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
                bail!("{}", pairing_failure(&a.reason))
            }
        }
        Ok(None) => bail!("daemon went away"),
        Err(_) => bail!("timed out waiting for the peer to confirm"),
    }
}

async fn pair(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    yes: bool,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let mut finished = d.receive_pairing_finished().await?;
    d.request_pair().await.map_err(into_anyhow)?;
    out!(
        "pairing requested with {}; waiting for the phone…",
        d.name().await?
    );
    out!("(pairing by QR code is the preferred way: `tether-cli qr`)");
    match wait_sas(&d, &mut finished).await? {
        Some(sas) => confirm_with_sas(&d, &sas, yes).await,
        None => {
            out!("paired with {}", d.name().await?);
            Ok(())
        }
    }
}

async fn confirm(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    yes: bool,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let sas = d.pairing_sas().await?;
    if sas.is_empty() {
        bail!(
            "no pairing in progress with {} (state {})",
            d.name().await?,
            d.pair_state().await?
        );
    }
    confirm_with_sas(&d, &sas, yes).await
}

async fn confirm_with_sas(d: &DeviceProxy<'_>, sas: &str, yes: bool) -> anyhow::Result<()> {
    match sas.split_at_checked(3) {
        Some((a, b)) if !b.is_empty() => out!("\n  Pairing code: {a}  {b}\n"),
        _ => out!("\n  Pairing code: {sas}\n"),
    }
    out!("Make sure the same code is shown on {}.", d.name().await?);
    let agreed = if yes {
        out!("--yes given: confirming without asking");
        true
    } else if !std::io::stdin().is_terminal() {
        bail!(
            "stdin is not a terminal; pass --yes to confirm the code, or run `tether-cli reject` (nothing was sent)"
        );
    } else {
        ask_yes("Do the codes match?")?
    };
    if agreed {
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

// ----- messages -------------------------------------------------------------

async fn conversations(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    limit: u32,
    refresh: bool,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    if refresh {
        let mut changed = d.receive_conversations_changed().await?;
        d.refresh_messages().await.map_err(into_anyhow)?;
        out!("refreshing…");
        let _ = tokio::time::timeout(Duration::from_secs(15), changed.next()).await;
    }
    let list = d.get_conversations(limit, 0).await.map_err(into_anyhow)?;
    if list.is_empty() {
        out!(
            "no conversations cached yet (is the device connected with the `messages` capability?)"
        );
        return Ok(());
    }
    for c in list {
        let unread = get_u64(&c, "unread_count");
        out!(
            "{:>8}  {}  {}{}  {}",
            get_str(&c, "thread_id"),
            fmt_time(get_u64(&c, "date_ms")),
            truncate(&get_str(&c, "display_name"), 28),
            if unread > 0 {
                format!(" ({unread} unread)")
            } else {
                String::new()
            },
            truncate(&get_str(&c, "snippet").replace('\n', " "), 60)
        );
    }
    Ok(())
}

fn print_message(m: &Dict, with_thread: bool) {
    let kind = get_str(m, "type");
    let arrow = match kind.as_str() {
        "inbox" => "<-",
        "failed" => "!!",
        "outbox" | "queued" => "..",
        _ => "->",
    };
    let who = if kind == "inbox" {
        let name = get_str(m, "sender_name");
        if name.is_empty() {
            get_strs(m, "addresses").join(",")
        } else {
            name
        }
    } else {
        "me".to_string()
    };
    let sim = get_i32(m, "sub_id");
    out!(
        "{} {} {}{}{}{}: {}",
        fmt_time(get_u64(m, "date_ms")),
        arrow,
        if with_thread {
            format!("[t{}] ", get_str(m, "thread_id"))
        } else {
            String::new()
        },
        who,
        if get_bool(m, "pending") {
            " (pending)"
        } else {
            ""
        },
        if sim >= 0 && with_thread {
            format!(" [sim {sim}]")
        } else {
            String::new()
        },
        get_str(m, "body").replace('\n', "\n      ")
    );
    for a in get_dicts(m, "attachments") {
        out!(
            "      attachment part_id={} {} {} bytes{}",
            get_str(&a, "part_id"),
            get_str(&a, "mime"),
            get_u64(&a, "size"),
            {
                let p = get_str(&a, "path");
                if p.is_empty() {
                    String::new()
                } else {
                    format!(" -> {p}")
                }
            }
        );
    }
}

async fn messages(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    thread: &str,
    limit: u32,
    mark_read: bool,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let list = d
        .get_messages(thread, 0, limit)
        .await
        .map_err(into_anyhow)?;
    if list.is_empty() {
        out!("no messages cached for thread {thread}");
    }
    for m in list.iter().rev() {
        print_message(m, false);
    }
    if mark_read {
        d.mark_thread_read(thread).await.map_err(into_anyhow)?;
        out!("marked read");
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn send(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    address: String,
    extra: Vec<String>,
    body: String,
    attach: Vec<String>,
    sim: i32,
    wait: bool,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let mut addresses = vec![address];
    addresses.extend(extra);
    let attach: Vec<String> = attach
        .iter()
        .map(|p| {
            std::fs::canonicalize(p)
                .map(|c| c.to_string_lossy().into_owned())
                .unwrap_or_else(|_| p.clone())
        })
        .collect();
    let addr_refs: Vec<&str> = addresses.iter().map(String::as_str).collect();
    let attach_refs: Vec<&str> = attach.iter().map(String::as_str).collect();
    let mut results = d.receive_message_send_result().await?;
    let request_id = d
        .send_message(&addr_refs, &body, sim, &attach_refs)
        .await
        .map_err(into_anyhow)?;
    out!("queued as {request_id}");
    if !wait {
        return Ok(());
    }
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        match tokio::time::timeout_at(deadline, results.next()).await {
            Ok(Some(sig)) => {
                let a = sig.args()?;
                if a.request_id != request_id {
                    continue;
                }
                if a.ok {
                    out!("sent (message id {})", a.message_id);
                    return Ok(());
                }
                bail!("send failed: {}", a.error);
            }
            Ok(None) => bail!("daemon went away"),
            Err(_) => bail!("no result within {} s", WAIT.as_secs()),
        }
    }
}

async fn attachment(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    part_id: &str,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let mut ready = d.receive_attachment_ready().await?;
    let path = d.request_attachment(part_id).await.map_err(into_anyhow)?;
    if !path.is_empty() {
        out!("{path}");
        return Ok(());
    }
    out!("fetching…");
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        match tokio::time::timeout_at(deadline, ready.next()).await {
            Ok(Some(sig)) => {
                let a = sig.args()?;
                if a.part_id != part_id {
                    continue;
                }
                if a.path.is_empty() {
                    bail!("attachment not available");
                }
                out!("{}", a.path);
                return Ok(());
            }
            Ok(None) => bail!("daemon went away"),
            Err(_) => bail!("timed out"),
        }
    }
}

async fn contacts(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    refresh: bool,
    lookup: Option<&str>,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    if refresh {
        let mut changed = d.receive_contacts_changed().await?;
        d.refresh_contacts().await.map_err(into_anyhow)?;
        out!("refreshing…");
        let _ = tokio::time::timeout(Duration::from_secs(30), changed.next()).await;
    }
    if let Some(addr) = lookup {
        let c = d.lookup_contact(addr).await.map_err(into_anyhow)?;
        if c.is_empty() {
            out!("no contact for {addr}");
        } else {
            print_contact(&c);
        }
        return Ok(());
    }
    let list = d.get_contacts().await.map_err(into_anyhow)?;
    out!("{} contacts", list.len());
    for c in list {
        print_contact(&c);
    }
    Ok(())
}

fn print_contact(c: &Dict) {
    let phones = c
        .get("phones")
        .and_then(|v| <Vec<(String, String)>>::try_from(v.clone()).ok())
        .unwrap_or_default();
    let emails = c
        .get("emails")
        .and_then(|v| <Vec<(String, String)>>::try_from(v.clone()).ok())
        .unwrap_or_default();
    out!(
        "{}{}  {}{}",
        if get_bool(c, "starred") { "* " } else { "  " },
        truncate(&get_str(c, "display_name"), 30),
        phones
            .iter()
            .map(|(t, n)| if t.is_empty() {
                n.clone()
            } else {
                format!("{n} ({t})")
            })
            .chain(emails.iter().map(|(_, e)| e.clone()))
            .collect::<Vec<_>>()
            .join(", "),
        {
            let p = get_str(c, "photo_path");
            if p.is_empty() {
                String::new()
            } else {
                format!("  [photo {p}]")
            }
        }
    );
}

// ----- media, volume, dnd, clipboard, status ---------------------------------

async fn media(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    action: Option<&str>,
    position_ms: Option<u64>,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    if let Some(action) = action {
        d.media_command("", action, position_ms.unwrap_or(0))
            .await
            .map_err(into_anyhow)?;
        out!("sent {action}");
        return Ok(());
    }
    let list = d.get_media_sessions().await.map_err(into_anyhow)?;
    if list.is_empty() {
        out!("no media sessions");
    }
    for (i, s) in list.iter().enumerate() {
        out!(
            "{}{} [{}] {} — {} ({}) {}/{} ms{}",
            if i == 0 { "* " } else { "  " },
            get_str(s, "app_name"),
            get_str(s, "id"),
            get_str(s, "title"),
            get_str(s, "artist"),
            get_str(s, "album"),
            get_u64(s, "position_ms"),
            get_u64(s, "duration_ms"),
            if get_bool(s, "playing") {
                " playing"
            } else {
                " paused"
            }
        );
        let art = get_str(s, "art_path");
        if !art.is_empty() {
            out!("    art: {art}");
        }
    }
    Ok(())
}

async fn volume(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    stream: Option<&str>,
    level: Option<u32>,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    if let (Some(s), Some(l)) = (stream, level) {
        d.set_volume(s, l).await.map_err(into_anyhow)?;
        out!("set {s} to {l}");
        return Ok(());
    }
    let list = d.get_volumes().await.map_err(into_anyhow)?;
    if list.is_empty() {
        out!("no volume information yet");
    }
    for (s, lvl, max, muted) in list {
        out!("{s:<13} {lvl}/{max}{}", if muted { " (muted)" } else { "" });
    }
    Ok(())
}

async fn dnd(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    filter: Option<&str>,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    if let Some(f) = filter {
        d.set_dnd(f).await.map_err(into_anyhow)?;
        out!("requested {f}");
        return Ok(());
    }
    out!(
        "dnd: {} (can change: {})",
        d.dnd_filter().await?,
        d.dnd_can_change().await?
    );
    Ok(())
}

async fn clipboard(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    action: &str,
    text: String,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    match action {
        "send" => {
            let text = if text.is_empty() {
                let mut buf = String::new();
                std::io::stdin().lock().read_to_string(&mut buf)?;
                buf
            } else {
                text
            };
            d.send_clipboard(&text).await.map_err(into_anyhow)?;
            out!("sent {} bytes", text.len());
        }
        "get" => out!("{}", d.last_clipboard().await?),
        _ => bail!("clipboard action must be `send <text>` or `get`"),
    }
    Ok(())
}

async fn status(conn: &Connection, daemon: &DaemonProxy<'_>, id: &str) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    out!("name:          {}", d.name().await?);
    out!(
        "connected:     {} (held: {})",
        d.connected().await?,
        d.held().await?
    );
    out!("capabilities:  {}", d.capabilities().await?.join(" "));
    out!(
        "wifi:          {:?} level {}",
        d.wifi_ssid().await?,
        d.wifi_level().await?
    );
    out!("airplane mode: {}", d.airplane_mode().await?);
    for (sub, carrier, net, level, data) in d.sims().await? {
        out!(
            "sim {sub}:         {carrier} {net} {level}/4{}",
            if data { " (data)" } else { "" }
        );
    }
    out!(
        "dnd:           {} (can change: {})",
        d.dnd_filter().await?,
        d.dnd_can_change().await?
    );
    out!("ringing:       {}", d.ringing().await?);
    Ok(())
}

// ----- files -----------------------------------------------------------------

fn print_transfer(t: &Dict) {
    out!(
        "{} {} {} {}/{} bytes{}",
        get_str(t, "transfer_id"),
        get_str(t, "direction"),
        get_str(t, "state"),
        get_u64(t, "bytes_done"),
        get_u64(t, "bytes_total"),
        {
            let e = get_str(t, "error");
            if e.is_empty() {
                String::new()
            } else {
                format!(" ({e})")
            }
        }
    );
    for f in get_dicts(t, "files") {
        out!(
            "    {} {} {}/{}{}",
            get_str(&f, "name"),
            get_str(&f, "state"),
            get_u64(&f, "bytes_done"),
            get_u64(&f, "size"),
            {
                let p = get_str(&f, "path");
                if p.is_empty() {
                    String::new()
                } else {
                    format!(" -> {p}")
                }
            }
        );
    }
}

async fn send_file(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    paths: Vec<String>,
    wait: bool,
) -> anyhow::Result<()> {
    if paths.is_empty() {
        bail!("no files given");
    }
    let d = device(conn, daemon, id).await?;
    let paths: Vec<String> = paths
        .iter()
        .map(|p| {
            std::fs::canonicalize(p)
                .map(|c| c.to_string_lossy().into_owned())
                .map_err(|e| anyhow!("{p}: {e}"))
        })
        .collect::<anyhow::Result<_>>()?;
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    let mut updates = d.receive_transfer_updated().await?;
    let tid = d.send_files(&refs).await.map_err(into_anyhow)?;
    out!("offered as {tid}");
    if !wait {
        return Ok(());
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3600);
    loop {
        match tokio::time::timeout_at(deadline, updates.next()).await {
            Ok(Some(sig)) => {
                let a = sig.args()?;
                let t = &a.transfer;
                if get_str(t, "transfer_id") != tid {
                    continue;
                }
                let state = get_str(t, "state");
                out!(
                    "{state} {}/{} bytes",
                    get_u64(t, "bytes_done"),
                    get_u64(t, "bytes_total")
                );
                match state.as_str() {
                    "done" => return Ok(()),
                    "failed" | "cancelled" | "rejected" => {
                        bail!("transfer {state}: {}", get_str(t, "error"))
                    }
                    _ => {}
                }
            }
            Ok(None) => bail!("daemon went away"),
            Err(_) => bail!("timed out"),
        }
    }
}

/// `send-file --notify`: the daemon offers the files and says in desktop
/// notifications what happens. Only when the daemon cannot be asked does
/// this program show one itself.
async fn send_file_notified(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    paths: Vec<String>,
) -> anyhow::Result<()> {
    let mut id = id.trim().to_ascii_lowercase();
    let full = id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit());
    if !full {
        // A prefix, as other commands take it. The file manager's entries
        // hold the whole id, which the daemon checks itself.
        match device(conn, daemon, &id).await {
            Ok(d) => id = d.id().await?,
            Err(e) => {
                desktop_notification(conn, "Files not sent", &format!("{e:#}")).await;
                return Err(e);
            }
        }
    }
    // The daemon looks at the paths from its own working directory.
    let paths: Vec<String> = paths.iter().map(|p| absolute_path(p)).collect();
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    match daemon.send_files_with_notification(&id, &refs).await {
        Ok(tid) => {
            out!("offered as {tid}");
            Ok(())
        }
        Err(e) => {
            if !is_daemon_answer(&e) {
                desktop_notification(
                    conn,
                    "Files not sent",
                    "Tetheron's daemon is not running or is an older version.",
                )
                .await;
            }
            Err(into_anyhow(e))
        }
    }
}

/// `path` as the daemon has to see it: without symbolic links when the file
/// exists, else made absolute as it is.
fn absolute_path(path: &str) -> String {
    std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned())
}

/// Whether `e` is the daemon's answer to a call it knows, in which case it
/// has told the user itself; anything else means it was not reached or does
/// not have the method.
fn is_daemon_answer(e: &zbus::Error) -> bool {
    match e {
        zbus::Error::MethodError(name, _, _) => {
            !matches!(
                name.as_str(),
                "org.freedesktop.DBus.Error.ServiceUnknown"
                    | "org.freedesktop.DBus.Error.NameHasNoOwner"
                    | "org.freedesktop.DBus.Error.UnknownMethod"
                    | "org.freedesktop.DBus.Error.UnknownObject"
                    | "org.freedesktop.DBus.Error.UnknownInterface"
                    | "org.freedesktop.DBus.Error.NoReply"
                    | "org.freedesktop.DBus.Error.Timeout"
                    | "org.freedesktop.DBus.Error.Disconnected"
            ) && !name
                .as_str()
                .starts_with("org.freedesktop.DBus.Error.Spawn")
        }
        _ => false,
    }
}

/// A plain desktop notification from this program.
async fn desktop_notification(conn: &Connection, summary: &str, body: &str) {
    let hints: HashMap<&str, zbus::Variant<'_>> =
        HashMap::from([("desktop-entry", zbus::Variant::from("org.tether.Tether"))]);
    let actions: [&str; 0] = [];
    let sent = conn
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "Tetheron",
                0u32,
                "org.tether.Tether",
                summary,
                body,
                &actions[..],
                hints,
                -1i32,
            ),
        )
        .await;
    if let Err(e) = sent {
        eprintln!("tether-cli: no desktop notification: {e}");
    }
}

// ----- photos ----------------------------------------------------------------

async fn photos(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    kind: &str,
    limit: u32,
    album: &str,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let mut changed = d.receive_media_items_changed().await?;
    let (mut items, mut more) = d
        .get_media_items(kind, limit, 0, album)
        .await
        .map_err(into_anyhow)?;
    if items.is_empty() && more {
        out!("index empty; asking the phone…");
        if tokio::time::timeout(Duration::from_secs(20), changed.next())
            .await
            .is_ok()
        {
            (items, more) = d
                .get_media_items(kind, limit, 0, album)
                .await
                .map_err(into_anyhow)?;
        }
    }
    for it in &items {
        out!(
            "{:>10}  {}  {:<28} {}x{} {} bytes  {}{}",
            get_str(it, "id"),
            fmt_time(get_u64(it, "date_ms")),
            truncate(&get_str(it, "name"), 28),
            get_u64(it, "width"),
            get_u64(it, "height"),
            get_u64(it, "size"),
            get_str(it, "album"),
            {
                let t = get_str(it, "thumb_path");
                if t.is_empty() {
                    String::new()
                } else {
                    format!("  [thumb {t}]")
                }
            }
        );
    }
    out!(
        "{} items{}",
        items.len(),
        if more { " (more available)" } else { "" }
    );
    Ok(())
}

async fn thumb(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    media_id: &str,
    size: u32,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let mut ready = d.receive_thumbnail_ready().await?;
    let path = d
        .request_thumbnail(media_id, size)
        .await
        .map_err(into_anyhow)?;
    if !path.is_empty() {
        out!("{path}");
        return Ok(());
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        match tokio::time::timeout_at(deadline, ready.next()).await {
            Ok(Some(sig)) => {
                let a = sig.args()?;
                if a.id != media_id {
                    continue;
                }
                if a.path.is_empty() {
                    bail!("thumbnail not available");
                }
                out!("{}", a.path);
                return Ok(());
            }
            Ok(None) => bail!("daemon went away"),
            Err(_) => bail!("timed out"),
        }
    }
}

async fn fetch(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    media_id: &str,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let mut fetched = d.receive_media_fetched().await?;
    let mut failed = d.receive_media_fetch_failed().await?;
    let rid = d.fetch_media(media_id).await.map_err(into_anyhow)?;
    out!("fetching ({rid})…");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    let mut reason = String::new();
    loop {
        tokio::select! {
            // The reason is signalled right before the empty `MediaFetched`.
            biased;
            Some(sig) = failed.next() => {
                let a = sig.args()?;
                if a.request_id == rid {
                    reason = a.error.clone();
                }
            }
            sig = fetched.next() => {
                let Some(sig) = sig else { bail!("daemon went away") };
                let a = sig.args()?;
                if a.request_id != rid {
                    continue;
                }
                if a.path.is_empty() {
                    if reason.is_empty() {
                        bail!("fetch failed");
                    }
                    bail!("fetch failed: {reason}");
                }
                out!("{}", a.path);
                return Ok(());
            }
            _ = tokio::time::sleep_until(deadline) => bail!("timed out"),
        }
    }
}

/// Which gallery items `save-photos` takes when no ids are given.
struct PhotoSelection {
    album: String,
    kind: String,
    since_ms: Option<u64>,
    limit: u32,
    all: bool,
}

/// `YYYY-MM-DD` (midnight UTC) or Unix time in milliseconds.
fn parse_since(v: &str) -> anyhow::Result<u64> {
    let v = v.trim();
    if let Ok(ms) = v.parse::<u64>() {
        return Ok(ms);
    }
    let parts: Vec<i64> = v
        .split('-')
        .map(|p| p.parse::<i64>())
        .collect::<Result<_, _>>()
        .map_err(|_| anyhow!("--since takes YYYY-MM-DD or milliseconds, got {v:?}"))?;
    let [y, m, d] = parts[..] else {
        bail!("--since takes YYYY-MM-DD or milliseconds, got {v:?}");
    };
    let last_day = match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    if !(1970..=9999).contains(&y) || !(1..=last_day).contains(&d) {
        bail!("--since: no such date {v:?}");
    }
    // Days from civil (Howard Hinnant's algorithm), the inverse of `fmt_time`.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Ok(u64::try_from(days * 86_400_000).unwrap_or(0))
}

/// Ids of the gallery items a selection names, newest first; pages
/// through the daemon's index and lets it ask the phone for more.
async fn select_photos(d: &DeviceProxy<'_>, sel: &PhotoSelection) -> anyhow::Result<Vec<String>> {
    const PAGE: u32 = 500;
    let mut changed = d.receive_media_items_changed().await?;
    let mut ids: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut before = 0u64;
    let mut waits = 0u32;
    loop {
        let (items, more) = d
            .get_media_items(&sel.kind, PAGE, before, &sel.album)
            .await
            .map_err(into_anyhow)?;
        let mut oldest = before;
        let mut reached_since = false;
        for it in &items {
            let date = get_u64(it, "date_ms");
            if sel.since_ms.is_some_and(|s| date < s) {
                reached_since = true;
                break;
            }
            oldest = date;
            let id = get_str(it, "id");
            if !id.is_empty() && seen.insert(id.clone()) {
                ids.push(id);
            }
            if sel.limit > 0 && ids.len() >= sel.limit as usize {
                return Ok(ids);
            }
        }
        if reached_since || !more {
            return Ok(ids);
        }
        if (items.len() as u32) < PAGE {
            // The index ends here for now; the daemon asked the phone.
            waits += 1;
            if waits > 40
                || tokio::time::timeout(Duration::from_secs(20), changed.next())
                    .await
                    .is_err()
            {
                return Ok(ids);
            }
            // Read the same page again: it has grown (known ids are skipped).
            continue;
        }
        if oldest == before {
            // A whole page with one timestamp: nothing older can be reached.
            return Ok(ids);
        }
        before = oldest;
    }
}

fn fmt_bytes(b: u64) -> String {
    if b >= 1 << 30 {
        format!("{:.1} GiB", b as f64 / (1u64 << 30) as f64)
    } else if b >= 1 << 20 {
        format!("{:.1} MiB", b as f64 / (1u64 << 20) as f64)
    } else {
        format!("{} KiB", b.div_ceil(1024))
    }
}

async fn save_photos(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    media_ids: Vec<String>,
    to: &str,
    sel: PhotoSelection,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let filtered = !sel.album.is_empty() || sel.kind != "all" || sel.since_ms.is_some();
    let ids = if !media_ids.is_empty() {
        media_ids
    } else if filtered || sel.all || sel.limit > 0 {
        out!("selecting items…");
        select_photos(&d, &sel).await?
    } else {
        bail!("give media ids, or select with --album / --kind / --since / --limit, or pass --all for the whole gallery");
    };
    if ids.is_empty() {
        out!("nothing to save");
        return Ok(());
    }
    // The daemon writes the files: it needs an absolute path.
    let dir = std::path::absolute(to).with_context(|| format!("resolving {to}"))?;
    let dir = dir.to_string_lossy().into_owned();
    let mut progress = d.receive_media_save_progress().await?;
    let mut items = d.receive_media_save_item().await?;
    let mut finished = d.receive_media_save_finished().await?;
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let job = d.save_media(&id_refs, &dir).await.map_err(into_anyhow)?;
    out!("saving {} items to {dir} (job {job})", ids.len());
    let tty = std::io::stderr().is_terminal();
    let mut interrupted = false;
    let (state, saved, failed) = loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c(), if !interrupted => {
                interrupted = true;
                eprintln!("\nstopping…");
                d.cancel_media_save(&job).await.map_err(into_anyhow)?;
            }
            Some(sig) = progress.next() => {
                let a = sig.args()?;
                if a.job == job && tty {
                    eprint!(
                        "\r\x1b[K{}/{} saved, {} failed, {} of {}",
                        a.done,
                        a.total,
                        a.failed,
                        fmt_bytes(a.bytes_done),
                        fmt_bytes(a.bytes_total)
                    );
                }
            }
            Some(sig) = items.next() => {
                let a = sig.args()?;
                if a.job == job && !a.error.is_empty() {
                    if tty {
                        eprint!("\r\x1b[K");
                    }
                    eprintln!("failed: {}: {}", a.id, a.error);
                }
            }
            sig = finished.next() => {
                let Some(sig) = sig else { bail!("daemon went away") };
                let a = sig.args()?;
                if a.job == job {
                    break (a.state.clone(), a.saved, a.failed);
                }
            }
        }
    };
    if tty {
        eprint!("\r\x1b[K");
    }
    out!("{state}: {saved} saved, {failed} failed, in {dir}");
    if state != "done" {
        bail!("the save was stopped before all items were written");
    }
    if failed > 0 {
        bail!("{failed} of {} items could not be saved", ids.len());
    }
    Ok(())
}

async fn delete_photo(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    media_ids: Vec<String>,
) -> anyhow::Result<()> {
    if media_ids.is_empty() {
        bail!("no ids given");
    }
    let d = device(conn, daemon, id).await?;
    let mut deleted = d.receive_media_deleted().await?;
    let refs: Vec<&str> = media_ids.iter().map(String::as_str).collect();
    let rid = d.delete_media(&refs).await.map_err(into_anyhow)?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        match tokio::time::timeout_at(deadline, deleted.next()).await {
            Ok(Some(sig)) => {
                let a = sig.args()?;
                if a.request_id != rid {
                    continue;
                }
                if a.needs_confirmation {
                    out!("the phone asks you to confirm on its screen…");
                    continue;
                }
                out!(
                    "deleted: {}  failed: {}",
                    a.deleted.join(", "),
                    a.failed.join(", ")
                );
                return Ok(());
            }
            Ok(None) => bail!("daemon went away"),
            Err(_) => bail!("timed out"),
        }
    }
}

// ----- watch -----------------------------------------------------------------

async fn watch(conn: &Connection, daemon: &DaemonProxy<'_>) -> anyhow::Result<()> {
    let name = bus_name();
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(name.as_str())
        .build()?;
    let mut stream =
        zbus::MessageStream::for_match_rule(rule, conn, std::num::NonZeroUsize::new(256)).await?;
    out!("watching {} (Ctrl-C to stop)", bus_name());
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
                let (_, changed, _): (String, HashMap<String, Variant<'_>>, Vec<String>) =
                    body.deserialize()?;
                let mut parts: Vec<String> = changed
                    .iter()
                    .map(|(k, v)| format!("{k}={}", fmt_value(v)))
                    .collect();
                parts.sort();
                format!("{} changed: {}", short_path(&path), parts.join(" "))
            }
            ("org.tether.Device1", "NotificationPosted") => {
                let (n,): (Dict,) = body.deserialize()?;
                format!(
                    "{} notification: [{}] {} — {}: {}",
                    short_path(&path),
                    get_str(&n, "key"),
                    get_str(&n, "app_name"),
                    get_str(&n, "title"),
                    get_str(&n, "text")
                )
            }
            ("org.tether.Device1", "MessageAdded") => {
                let (m,): (Dict,) = body.deserialize()?;
                format!(
                    "{} message {} [t{}] {} {}: {}",
                    short_path(&path),
                    get_str(&m, "id"),
                    get_str(&m, "thread_id"),
                    get_str(&m, "type"),
                    get_strs(&m, "addresses").join(","),
                    truncate(&get_str(&m, "body").replace('\n', " "), 80)
                )
            }
            ("org.tether.Device1", "TransferUpdated") => {
                let (t,): (Dict,) = body.deserialize()?;
                format!(
                    "{} transfer {} {} {} {}/{}",
                    short_path(&path),
                    get_str(&t, "transfer_id"),
                    get_str(&t, "direction"),
                    get_str(&t, "state"),
                    get_u64(&t, "bytes_done"),
                    get_u64(&t, "bytes_total")
                )
            }
            ("org.tether.Device1", "MediaSessionsChanged") => {
                let (list,): (Vec<Dict>,) = body.deserialize()?;
                match list.first() {
                    Some(s) => format!(
                        "{} media: {} — {} ({}){}",
                        short_path(&path),
                        get_str(s, "title"),
                        get_str(s, "artist"),
                        get_str(s, "app_name"),
                        if get_bool(s, "playing") {
                            " playing"
                        } else {
                            " paused"
                        }
                    ),
                    None => format!("{} media: none", short_path(&path)),
                }
            }
            ("org.tether.Device1", "VolumesChanged") => {
                let (list,): (Vec<(String, u32, u32, bool)>,) = body.deserialize()?;
                format!(
                    "{} volumes: {}",
                    short_path(&path),
                    list.iter()
                        .map(|(s, l, m, _)| format!("{s}={l}/{m}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            }
            ("org.tether.Device1", "MessageSendResult") => {
                let (rid, ok, err, mid): (String, bool, String, String) = body.deserialize()?;
                format!(
                    "{} send result {rid}: ok={ok} {err} {mid}",
                    short_path(&path)
                )
            }
            ("org.tether.Device1", "ShareReceived") => {
                let (text, url, open): (String, String, bool) = body.deserialize()?;
                format!(
                    "{} share: open={open} url={url:?} text={text:?}",
                    short_path(&path)
                )
            }
            ("org.tether.Device1", "MediaDeleted") => {
                let (rid, deleted, failed, confirm): (String, Vec<String>, Vec<String>, bool) =
                    body.deserialize()?;
                format!(
                    "{} media deleted {rid}: deleted={deleted:?} failed={failed:?} needs_confirmation={confirm}",
                    short_path(&path)
                )
            }
            ("org.tether.Device1", "MediaFetched") => {
                let (rid, id, p): (String, String, String) = body.deserialize()?;
                format!("{} media fetched {rid} {id}: {p}", short_path(&path))
            }
            ("org.tether.Device1", "AttachmentReady")
            | ("org.tether.Device1", "ThumbnailReady") => {
                let (id, p): (String, String) = body.deserialize()?;
                format!("{} {member}: {id} -> {p}", short_path(&path))
            }
            ("org.tether.Device1", "NotificationRemoved")
            | ("org.tether.Device1", "ReplyRequested")
            | ("org.tether.Device1", "MessageRemoved")
            | ("org.tether.Device1", "ClipboardReceived")
            | ("org.tether.Device1", "FileReceived") => {
                let (key,): (String,) = body.deserialize()?;
                format!("{} {member}: {key}", short_path(&path))
            }
            ("org.tether.Device1", "CallStateChanged") => {
                let (list,): (Vec<Dict>,) = body.deserialize()?;
                if list.is_empty() {
                    format!("{} calls: none", short_path(&path))
                } else {
                    format!(
                        "{} calls: {}",
                        short_path(&path),
                        list.iter().map(fmt_call).collect::<Vec<_>>().join("; ")
                    )
                }
            }
            ("org.tether.Device1", "IncomingCall") => {
                let (c,): (Dict,) = body.deserialize()?;
                format!(
                    "{} INCOMING CALL {} (answer with `tether-cli answer {}`)",
                    short_path(&path),
                    fmt_call(&c),
                    short_path(&path)
                )
            }
            ("org.tether.Device1", "CallCommandFailed") => {
                let (rid, err): (String, String) = body.deserialize()?;
                format!("{} call command {rid} failed: {err}", short_path(&path))
            }
            ("org.tether.Device1", "BluetoothPairing") => {
                let (stage, detail): (String, String) = body.deserialize()?;
                format!("{} Bluetooth pairing: {stage} {detail}", short_path(&path))
            }
            ("org.tether.Device1", "PairingFinished") => {
                let (ok, reason): (bool, String) = body.deserialize()?;
                format!(
                    "{} PairingFinished: success={ok} {reason}",
                    short_path(&path)
                )
            }
            ("org.tether.Device1", "ConversationsChanged")
            | ("org.tether.Device1", "CallLogChanged")
            | ("org.tether.Device1", "ContactsChanged")
            | ("org.tether.Device1", "MediaItemsChanged") => {
                format!("{} {member}", short_path(&path))
            }
            ("org.tether.Daemon1", "FileOffered") => {
                let (dev, tid, files): (OwnedObjectPath, String, Vec<(String, u64, String)>) =
                    body.deserialize()?;
                format!(
                    "FileOffered from {}: {tid} {} (accept with `tether-cli accept-file {} {tid}`)",
                    short(&dev),
                    files
                        .iter()
                        .map(|(n, s, _)| format!("{n} ({s} bytes)"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    short(&dev)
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

fn fmt_value(v: &Variant<'_>) -> String {
    match v {
        Variant::Str(s) => format!("{:?}", s.as_str()),
        Variant::Bool(b) => b.to_string(),
        Variant::I32(i) => i.to_string(),
        Variant::U32(u) => u.to_string(),
        Variant::U64(u) => u.to_string(),
        Variant::Array(a) => format!(
            "[{}]",
            a.iter().map(fmt_value).collect::<Vec<_>>().join(",")
        ),
        Variant::Structure(s) => format!(
            "({})",
            s.fields()
                .iter()
                .map(fmt_value)
                .collect::<Vec<_>>()
                .join(",")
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

fn fmt_call(c: &Dict) -> String {
    let name = get_str(c, "display_name");
    let number = get_str(c, "number");
    let who = if name.is_empty() || name == number {
        number.clone()
    } else {
        format!("{name} <{number}>")
    };
    let mut flags = Vec::new();
    if get_bool(c, "muted") {
        flags.push("muted".to_string());
    }
    if get_bool(c, "audio_on_pc") {
        flags.push("audio on pc".to_string());
    }
    if c.contains_key("sub_id") && get_i32(c, "sub_id") >= 0 {
        flags.push(format!("sim {}", get_i32(c, "sub_id")));
    }
    let connected = get_u64(c, "connected_ms");
    if connected > 0 && get_str(c, "status") == "active" {
        let secs = (now_ms().saturating_sub(connected)) / 1000;
        flags.push(format!("{}:{:02}", secs / 60, secs % 60));
    }
    format!(
        "[{}] {} {} {} route={}{}",
        get_str(c, "id"),
        get_str(c, "status"),
        get_str(c, "direction"),
        who,
        get_str(c, "route"),
        if flags.is_empty() {
            String::new()
        } else {
            format!(" ({})", flags.join(", "))
        }
    )
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

async fn calls(conn: &Connection, daemon: &DaemonProxy<'_>, id: &str) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let list = d.calls().await?;
    if list.is_empty() {
        out!("no calls");
    }
    for c in &list {
        out!("{}", fmt_call(c));
    }
    out!(
        "control: {}  dial: {}  audio: {}  missed: {}  bluetooth: {}{}",
        d.can_control_calls().await?,
        d.can_dial().await?,
        d.call_audio().await?,
        d.missed_calls().await?,
        d.bt_state().await?,
        match d.bt_address().await?.as_str() {
            "" => String::new(),
            a => format!(" ({a})"),
        }
    );
    Ok(())
}

/// Send a call command and report a `CallCommandFailed` arriving shortly after.
async fn call_action(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    action: &str,
    call_id: Option<&str>,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let mut failed = d.receive_call_command_failed().await?;
    let call_id = call_id.unwrap_or("");
    match action {
        "answer" => d.answer_call(call_id).await,
        "reject" => d.reject_call(call_id).await,
        "hangup" => d.hang_up_call(call_id).await,
        _ => d.silence_call(call_id).await,
    }
    .map_err(into_anyhow)?;
    if let Ok(Some(sig)) = tokio::time::timeout(Duration::from_secs(3), failed.next()).await {
        let a = sig.args()?;
        bail!("{action} failed: {}", a.error);
    }
    out!("{action}: ok");
    Ok(())
}

/// D-Bus error of `Dial` when the phone has no default SIM for calls.
const CHOOSE_SIM_ERROR: &str = "org.tether.Error.ChooseSim";
/// D-Bus error of `Dial` when the phone has no SIM with the given id.
const UNKNOWN_SIM_ERROR: &str = "org.tether.Error.UnknownSim";

/// The message for a call that needs (another) `--sim`, listing the
/// phone's SIMs; `unknown` is the id the phone does not have.
async fn choose_sim(d: &DeviceProxy<'_>, id: &str, number: &str, unknown: Option<i32>) -> String {
    let mut text = match unknown {
        Some(sim) => format!("the phone has no SIM {sim} that can place calls; its SIMs:"),
        None => "the phone has no default SIM for calls; choose one with --sim <id>:".to_string(),
    };
    for (sub, carrier, net, _, _) in d.sims().await.unwrap_or_default() {
        text.push_str(&format!("\n  {sub}  {carrier} {net}"));
    }
    text.push_str(&format!("\ne.g. tether-cli dial {id} {number} --sim <id>"));
    text
}

async fn dial(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    number: &str,
    sim: i32,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let mut failed = d.receive_call_command_failed().await?;
    let mut states = d.receive_call_state_changed().await?;
    let rid = match d.dial(number, sim).await {
        Ok(rid) => rid,
        Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == CHOOSE_SIM_ERROR => {
            bail!("{}", choose_sim(&d, id, number, None).await)
        }
        Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == UNKNOWN_SIM_ERROR => {
            bail!("{}", choose_sim(&d, id, number, Some(sim)).await)
        }
        Err(e) => return Err(into_anyhow(e)),
    };
    out!("dialling {number} (request {rid})");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(16);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                out!("no call state yet; see `tether-cli calls {id}`");
                return Ok(());
            }
            Some(sig) = failed.next() => {
                let a = sig.args()?;
                if a.request_id == rid {
                    if a.error == "choose_sim" {
                        bail!("{}", choose_sim(&d, id, number, None).await);
                    }
                    if a.error == "unknown_sim" {
                        bail!("{}", choose_sim(&d, id, number, Some(sim)).await);
                    }
                    bail!("dial failed: {}", a.error);
                }
            }
            Some(sig) = states.next() => {
                let a = sig.args()?;
                if let Some(c) = a.calls.iter().find(|c| get_str(c, "direction") == "outgoing") {
                    out!("{}", fmt_call(c));
                    return Ok(());
                }
            }
        }
    }
}

async fn calllog(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    missed: bool,
    limit: u32,
    seen: bool,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let mut shown = 0u32;
    let mut before = 0u64;
    // Page through the cache until `limit` matching entries were shown.
    'outer: loop {
        let page = d.get_call_log(before, 200).await.map_err(into_anyhow)?;
        if page.is_empty() {
            break;
        }
        for e in &page {
            before = get_u64(e, "date_ms");
            let t = get_str(e, "type");
            if missed && t != "missed" {
                continue;
            }
            let name = get_str(e, "name");
            let number = get_str(e, "number");
            let who = if name.is_empty() {
                number.clone()
            } else {
                format!("{name} <{number}>")
            };
            let dur = get_u64(e, "duration_s");
            let sim = get_i32(e, "sub_id");
            out!(
                "{}  {:<9} {:>2}:{:02}  {}{}{}",
                fmt_time(get_u64(e, "date_ms")),
                t,
                dur / 60,
                dur % 60,
                who,
                if e.contains_key("sub_id") && sim >= 0 {
                    format!("  [sim {sim}]")
                } else {
                    String::new()
                },
                if get_bool(e, "new") && t == "missed" {
                    "  (new)"
                } else {
                    ""
                }
            );
            shown += 1;
            if shown >= limit {
                break 'outer;
            }
        }
        if before == 0 {
            break;
        }
    }
    if shown == 0 {
        out!("no calls in the cached call log");
    }
    out!("unseen missed calls: {}", d.missed_calls().await?);
    if seen {
        d.mark_calls_seen().await.map_err(into_anyhow)?;
        out!("marked seen");
    }
    Ok(())
}

async fn bt(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    action: &str,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    match action {
        "status" => {
            out!("state:   {}", d.bt_state().await?);
            let addr = d.bt_address().await?;
            out!("address: {}", if addr.is_empty() { "-" } else { &addr });
            out!("audio:   {}", d.call_audio().await?);
            Ok(())
        }
        "pair" => {
            let mut stages = d.receive_bluetooth_pairing().await?;
            d.pair_bluetooth().await.map_err(into_anyhow)?;
            out!("pairing started (compare the code on the phone)");
            let deadline = tokio::time::Instant::now() + Duration::from_secs(240);
            loop {
                match tokio::time::timeout_at(deadline, stages.next()).await {
                    Ok(Some(sig)) => {
                        let a = sig.args()?;
                        match a.stage.as_str() {
                            "confirm" => out!(
                                "confirm: code {} — accept on the phone if it shows the same",
                                a.detail
                            ),
                            "done" => {
                                out!("done: paired and connected ({})", a.detail);
                                return Ok(());
                            }
                            "failed" => bail!("Bluetooth pairing failed: {}", a.detail),
                            other => out!("{other} {}", a.detail),
                        }
                    }
                    Ok(None) => bail!("daemon went away"),
                    Err(_) => bail!("pairing did not finish within 4 minutes"),
                }
            }
        }
        "connect" => {
            d.connect_bluetooth().await.map_err(into_anyhow)?;
            out!("state: {}", d.bt_state().await?);
            Ok(())
        }
        "disconnect" => {
            d.disconnect_bluetooth().await.map_err(into_anyhow)?;
            out!("state: {}", d.bt_state().await?);
            Ok(())
        }
        other => bail!("unknown bt action {other:?}; one of status, pair, connect, disconnect"),
    }
}

fn print_grants(items: &[(String, bool, String)]) {
    for (name, granted, detail) in items {
        out!(
            "{:<26} {}{}",
            name,
            if *granted { "granted" } else { "missing" },
            if detail.is_empty() {
                String::new()
            } else {
                format!("  ({detail})")
            }
        );
    }
}

async fn enhance_status(daemon: &DaemonProxy<'_>, d: &DeviceProxy<'_>) -> anyhow::Result<()> {
    let version = daemon.adb_version().await?;
    out!(
        "adb:        {}{}",
        daemon.adb_state().await?,
        if version.is_empty() {
            String::new()
        } else {
            format!(" ({version})")
        }
    );
    let detail = d.enhanced_detail().await?;
    out!(
        "state:      {}{}",
        d.enhanced_state().await?,
        if detail.is_empty() {
            String::new()
        } else {
            format!(" ({detail})")
        }
    );
    let or_dash = |s: String| if s.is_empty() { "-".to_string() } else { s };
    out!("serial:     {}", or_dash(d.adb_serial().await?));
    out!("transport:  {}", or_dash(d.adb_transport().await?));
    out!("can re-arm: {}", d.can_rearm_adb().await?);
    out!(
        "abilities:  {}",
        or_dash(d.enhanced_abilities().await?.join(" "))
    );
    for m in d.mirrors().await? {
        out!(
            "mirror:     {} {}{}",
            get_str(&m, "id"),
            get_str(&m, "kind"),
            if get_bool(&m, "screen_off") {
                " (screen off)"
            } else {
                ""
            }
        );
    }
    Ok(())
}

/// Follow `AdbPairingChanged` until `done` or `failed`.
async fn follow_adb_pairing(
    mut stages: proxies::AdbPairingChangedStream,
    limit: Duration,
) -> anyhow::Result<String> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        match tokio::time::timeout_at(deadline, stages.next()).await {
            Ok(Some(sig)) => {
                let a = sig.args()?;
                match a.stage.as_str() {
                    "waiting" => out!("waiting for the phone..."),
                    "pairing" => out!("pairing with {}", a.detail),
                    "connecting" => out!("paired; connecting to {}", a.detail),
                    "linking" => out!("connected; linking adb device {}", a.detail),
                    "done" => return Ok(a.detail.to_string()),
                    "failed" => bail!("adb pairing failed: {}", a.detail),
                    other => out!("{other} {}", a.detail),
                }
            }
            Ok(None) => bail!("daemon went away"),
            Err(_) => bail!("pairing did not finish in time"),
        }
    }
}

async fn enhance(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    action: &str,
    arg: Option<&str>,
    invert: bool,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let own_id = d.id().await?;
    let paired_with = |linked: &str| {
        if linked == own_id {
            out!("done: this phone is linked");
        } else {
            out!(
                "done, but the phone that paired is another Tetheron device: {}",
                &linked[..linked.len().min(12)]
            );
        }
    };
    match action {
        "status" => enhance_status(daemon, &d).await,
        "setup" => {
            d.set_up_enhanced().await.map_err(into_anyhow)?;
            // The helper takes a second or two to say hello.
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if matches!(d.enhanced_state().await?.as_str(), "ready" | "error") {
                    break;
                }
            }
            enhance_status(daemon, &d).await
        }
        "pair" => {
            let stages = daemon.receive_adb_pairing_changed().await?;
            let (payload, name) = daemon.start_adb_pairing().await.map_err(into_anyhow)?;
            let image = terminal_qr(&payload, invert)?;
            out!("{image}");
            out!("On the phone: Settings > Developer options > Wireless debugging >");
            out!("Pair device with QR code, and scan the code above ({name}).");
            out!("No camera? Choose \"Pair device with pairing code\" there and run");
            out!("`tether-cli enhance <id> code <6 digits>` in another terminal.");
            out!("(Use --invert on a light terminal. Ctrl+C cancels.)");
            let result = tokio::select! {
                r = follow_adb_pairing(stages, Duration::from_secs(330)) => r,
                _ = tokio::signal::ctrl_c() => {
                    let _ = daemon.cancel_adb_pairing().await;
                    bail!("cancelled");
                }
            };
            paired_with(&result?);
            Ok(())
        }
        "code" => {
            let code = arg.ok_or_else(|| anyhow!("usage: enhance <id> code <6-digit code>"))?;
            let stages = daemon.receive_adb_pairing_changed().await?;
            daemon
                .pair_adb_with_code(code)
                .await
                .map_err(into_anyhow)?;
            let linked = follow_adb_pairing(stages, Duration::from_secs(120)).await?;
            paired_with(&linked);
            Ok(())
        }
        "grants" => {
            let items = match arg {
                None => d.get_grants().await.map_err(into_anyhow)?,
                Some("apply") => d.apply_grants(&[]).await.map_err(into_anyhow)?,
                Some(other) => bail!("unknown grants argument {other:?}; use `grants` or `grants apply`"),
            };
            print_grants(&items);
            Ok(())
        }
        "restart" => {
            d.restart_helper().await.map_err(into_anyhow)?;
            // Start polling after the change signal reached the proxy's
            // property cache; the helper takes a second or two.
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if matches!(d.enhanced_state().await?.as_str(), "ready" | "error") {
                    break;
                }
            }
            enhance_status(daemon, &d).await
        }
        "rearm" => {
            d.enable_wireless_debugging().await.map_err(into_anyhow)?;
            out!("asked the phone to switch Wireless debugging on");
            Ok(())
        }
        other => bail!(
            "unknown enhance action {other:?}; one of status, setup, pair, code, grants, restart, rearm"
        ),
    }
}

/// `mirror <id>`: the window belongs to the GTK app (`tether --mirror <device id>`).
async fn mirror(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    screen_off: bool,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let state = d.enhanced_state().await?;
    if state != "ready" {
        let detail = d.enhanced_detail().await?;
        bail!(
            "the enhanced tier is not ready (state {state}{}); see `tether-cli enhance {id} status`",
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        );
    }
    let mut args = vec!["--mirror".to_string(), d.id().await?];
    if screen_off {
        args.push("--screen-off".into());
    }
    exec_gtk_app(&args)
}

/// Replace this process with the GTK app: `$TETHER_APP`, else the `tether`
/// binary next to this one (so a build tree or a relocated install starts
/// its own app, not an older one on `PATH`), else `tether` from `PATH`.
fn exec_gtk_app(args: &[String]) -> anyhow::Result<()> {
    let sibling = || {
        let p = std::env::current_exe().ok()?.parent()?.join("tether");
        p.is_file().then(|| p.to_string_lossy().into_owned())
    };
    let app = std::env::var("TETHER_APP")
        .ok()
        .filter(|a| !a.trim().is_empty())
        .or_else(sibling)
        .unwrap_or_else(|| "tether".to_string());
    let mut cmd = std::process::Command::new(&app);
    cmd.args(args);
    use std::os::unix::process::CommandExt;
    // Only returns on failure.
    let err = cmd.exec();
    Err(anyhow!("cannot start {app}: {err}"))
}

async fn apps(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    system: bool,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let list = d.get_apps().await.map_err(into_anyhow)?;
    if list.is_empty() {
        out!("no apps known yet (the phone sends the list when it connects)");
        return Ok(());
    }
    let mut hidden = 0;
    for a in &list {
        if get_bool(a, "system") && !system {
            hidden += 1;
            continue;
        }
        out!(
            "{:<44} {}{}",
            get_str(a, "package"),
            get_str(a, "label"),
            if get_str(a, "icon").is_empty() {
                "  (no icon yet)"
            } else {
                ""
            }
        );
    }
    if hidden > 0 {
        out!("({hidden} system apps hidden; use --system)");
    }
    Ok(())
}

/// `app <id> <package>`: the window belongs to the GTK app (`tether --app <device id> <package>`).
async fn app(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    package: &str,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    let state = d.enhanced_state().await?;
    if state != "ready" {
        bail!(
            "the enhanced tier is not ready (state {state}); see `tether-cli enhance {id} status`"
        );
    }
    if !d
        .enhanced_abilities()
        .await?
        .iter()
        .any(|a| a == "display.new")
    {
        bail!("app windows do not work on this phone's Android build");
    }
    exec_gtk_app(&["--app".to_string(), d.id().await?, package.to_string()])
}

async fn phone_audio(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    state: Option<&str>,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    if let Some(v) = state {
        let on = parse_bool(v)?;
        d.set_phone_audio(on).await.map_err(into_anyhow)?;
        // Starting the capture takes a moment; wait for a settled state.
        for _ in 0..16 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if d.phone_audio_state().await? != "starting" {
                break;
            }
        }
    }
    let detail = d.phone_audio_detail().await?;
    out!(
        "phone audio: {} ({}{})",
        if d.phone_audio().await? { "on" } else { "off" },
        d.phone_audio_state().await?,
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    );
    Ok(())
}

fn get_f64(n: &Dict, key: &str) -> f64 {
    n.get(key)
        .and_then(|v| f64::try_from(v).ok())
        .unwrap_or(0.0)
}

/// The `ConfigureWebcam` entry for a `webcam <id> <action> <value>` command;
/// `None` for an action that is not a setting.
fn webcam_setting(
    action: &str,
    arg: Option<&str>,
) -> anyhow::Result<Option<(&'static str, Variant<'static>)>> {
    let value = || arg.ok_or_else(|| anyhow!("`webcam <id> {action}` needs a value"));
    Ok(Some(match action {
        "camera" => {
            let camera = value()?.trim().to_string();
            if camera.is_empty() {
                bail!("expected front, back or a camera id (see `webcam <id> cameras`)");
            }
            ("camera", Variant::from(camera))
        }
        "rotate" | "rotation" => {
            let v = value()?;
            match v.trim().parse::<u32>() {
                Ok(r) if [0, 90, 180, 270].contains(&r) => ("rotation", Variant::from(r)),
                _ => bail!("expected 0, 90, 180 or 270, got {v:?}"),
            }
        }
        "flip" => ("flip", Variant::from(parse_bool(value()?)?)),
        "torch" => ("torch", Variant::from(parse_bool(value()?)?)),
        "zoom" => {
            let v = value()?;
            match v.trim().trim_end_matches(['x', 'X']).parse::<f64>() {
                Ok(z) if z.is_finite() && z >= 1.0 => ("zoom", Variant::from(z)),
                _ => bail!("expected a zoom factor of 1.0 or more, got {v:?}"),
            }
        }
        _ => return Ok(None),
    }))
}

fn fmt_camera(c: &Dict) -> String {
    let sizes = c
        .get("sizes")
        .and_then(|v| <Vec<(u32, u32)>>::try_from(v.clone()).ok())
        .unwrap_or_default();
    let fps = c
        .get("fps")
        .and_then(|v| <Vec<u32>>::try_from(v.clone()).ok())
        .unwrap_or_default();
    let max_zoom = get_f64(c, "max_zoom");
    format!(
        "{:<4} {:<9} sensor {:>3}°  {}  {} fps{}{}",
        get_str(c, "id"),
        get_str(c, "facing"),
        get_u64(c, "sensor_orientation"),
        if sizes.is_empty() {
            "no sizes".to_string()
        } else {
            sizes
                .iter()
                .map(|(w, h)| format!("{w}x{h}"))
                .collect::<Vec<_>>()
                .join(" ")
        },
        fps.iter().map(u32::to_string).collect::<Vec<_>>().join("/"),
        if max_zoom > 1.0 {
            format!("  zoom up to {max_zoom}x")
        } else {
            String::new()
        },
        if get_bool(c, "torch") { "  torch" } else { "" }
    )
}

async fn webcam_status(d: &DeviceProxy<'_>) -> anyhow::Result<()> {
    let detail = d.webcam_detail().await?;
    out!(
        "webcam: {} ({}{})",
        if d.webcam().await? { "on" } else { "off" },
        d.webcam_state().await?,
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    );
    let info = d.webcam_info().await?;
    if !info.is_empty() {
        out!(
            "  streaming: camera {} ({}) {}x{} at {} fps -> {}x{} at {} fps, decoder {}",
            get_str(&info, "camera"),
            get_str(&info, "facing"),
            get_u64(&info, "width"),
            get_u64(&info, "height"),
            get_u64(&info, "fps"),
            get_u64(&info, "out_width"),
            get_u64(&info, "out_height"),
            get_u64(&info, "out_fps"),
            get_str(&info, "decoder")
        );
    }
    let s = d.webcam_settings().await?;
    out!(
        "  settings: camera {}, rotation {}, flip {}, torch {}, zoom {}",
        get_str(&s, "camera"),
        get_u64(&s, "rotation"),
        if get_bool(&s, "flip") { "on" } else { "off" },
        if get_bool(&s, "torch") { "on" } else { "off" },
        get_f64(&s, "zoom")
    );
    Ok(())
}

async fn webcam(
    conn: &Connection,
    daemon: &DaemonProxy<'_>,
    id: &str,
    action: &str,
    arg: Option<&str>,
) -> anyhow::Result<()> {
    let d = device(conn, daemon, id).await?;
    match action {
        "status" => {}
        "on" | "off" => {
            let on = action == "on";
            d.set_webcam(on).await.map_err(|e| match e {
                zbus::Error::FDO(f) if f.to_string().contains("busy") => {
                    anyhow!("another phone is the webcam; switch it off there first")
                }
                other => into_anyhow(other),
            })?;
            // Starting the camera takes a moment; wait for a settled state.
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if d.webcam_state().await? != "starting" {
                    break;
                }
            }
            if on && daemon.webcam_setup_state().await? != "ready" {
                out!("the virtual camera is not set up; see `tether-cli webcam-setup`");
            }
        }
        "cameras" => {
            let cameras = d.cameras().await?;
            if cameras.is_empty() {
                out!("no cameras known yet (the list is read when the enhanced tier is ready)");
            }
            for c in &cameras {
                out!("{}", fmt_camera(c));
            }
            return Ok(());
        }
        other => match webcam_setting(other, arg)? {
            Some((key, value)) => {
                d.configure_webcam(HashMap::from([(key, value)]))
                    .await
                    .map_err(into_anyhow)?;
                // A camera change restarts the capture.
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            None => bail!(
                "unknown webcam action {other:?} (status, on, off, cameras, camera, rotate, flip, torch, zoom)"
            ),
        },
    }
    webcam_status(&d).await
}

async fn webcam_setup(daemon: &DaemonProxy<'_>, action: &str) -> anyhow::Result<()> {
    match action {
        // Look again: the package may have been installed since the daemon started.
        "status" => daemon.refresh_webcam_setup().await.map_err(into_anyhow)?,
        "load" | "persist" | "remove" => {
            out!("asking for permission to set up the virtual camera…");
            daemon.set_up_webcam(action).await.map_err(into_anyhow)?;
        }
        other => bail!("unknown action {other:?} (status, load, persist, remove)"),
    }
    let state = daemon.webcam_setup_state().await?;
    let detail = daemon.webcam_setup_detail().await?;
    let device = daemon.webcam_device().await?;
    out!(
        "virtual camera: {state}{}{}",
        if device.is_empty() {
            String::new()
        } else {
            format!(" ({device})")
        },
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    );
    out!(
        "  created at every boot: {}",
        if daemon.webcam_persistent().await? {
            "yes"
        } else {
            "no"
        }
    );
    let owner = daemon.webcam_owner().await?;
    if !owner.is_empty() {
        out!("  used by: {}", &owner[..owner.len().min(12)]);
    }
    match state.as_str() {
        "not_loaded" | "no_device" => {
            out!("  next: `tether-cli webcam-setup load` (or `persist` to keep it across reboots)")
        }
        "ready" if owner.is_empty() => out!("  next: `tether-cli webcam <id> on`"),
        _ => {}
    }
    Ok(())
}

fn completion_script(shell: CompletionShell) -> Vec<u8> {
    let shell = match shell {
        CompletionShell::Bash => clap_complete::Shell::Bash,
        CompletionShell::Zsh => clap_complete::Shell::Zsh,
        CompletionShell::Fish => clap_complete::Shell::Fish,
    };
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut Cli::command(), "tether-cli", &mut script);
    if shell == clap_complete::Shell::Bash {
        script = repair_bash_script(script);
    }
    script
}

/// clap_complete gives a subcommand's handler in the bash script another
/// name than the one its dispatch loop sets when the program's name has a
/// hyphen (clap-rs/clap#6421), so nothing after the first word is
/// completed. Name the handlers as the dispatch loop does.
fn repair_bash_script(script: Vec<u8>) -> Vec<u8> {
    String::from_utf8(script)
        .expect("the completion script is UTF-8")
        .replace("tether__subcmd__cli__subcmd__", "tether__cli__subcmd__")
        .into_bytes()
}

/// Like `out!`, a closed stdout is not an error.
fn print_completions(shell: CompletionShell) {
    let mut so = std::io::stdout().lock();
    let _ = so
        .write_all(&completion_script(shell))
        .and_then(|()| so.flush());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_scripts_name_every_subcommand() {
        for shell in CompletionShell::value_variants() {
            let script = String::from_utf8(completion_script(*shell)).unwrap();
            for command in Cli::command().get_subcommands() {
                assert!(
                    script.contains(command.get_name()),
                    "{shell:?} does not complete {}",
                    command.get_name()
                );
            }
        }
    }

    /// Every name the bash script's dispatch loop sets has a handler.
    #[test]
    fn bash_completion_handles_every_subcommand() {
        let script = String::from_utf8(completion_script(CompletionShell::Bash)).unwrap();
        let names: Vec<&str> = script
            .lines()
            .filter_map(|line| line.trim().strip_prefix("cmd=\""))
            .filter_map(|rest| rest.strip_suffix('"'))
            .filter(|name| !name.is_empty())
            .collect();
        assert!(names.len() > Cli::command().get_subcommands().count());
        for name in names {
            assert!(
                script.contains(&format!("\n        {name})\n")),
                "no handler for {name}"
            );
        }
    }

    #[test]
    fn completions_takes_the_shells_name() {
        for name in ["bash", "zsh", "fish"] {
            assert!(Cli::try_parse_from(["tether-cli", "completions", name]).is_ok());
        }
        assert!(Cli::try_parse_from(["tether-cli", "completions", "tcsh"]).is_err());
        assert!(Cli::try_parse_from(["tether-cli", "completions"]).is_err());
    }

    #[test]
    fn notify_tells_the_daemons_answer_from_no_daemon() {
        let error = |name: &str| {
            let msg = zbus::message::Message::method_call("/", "M")
                .build(&())
                .unwrap();
            zbus::Error::MethodError(name.try_into().unwrap(), Some("text".into()), msg)
        };
        // The daemon said why and has shown a notification itself.
        assert!(is_daemon_answer(&error(
            "org.freedesktop.DBus.Error.Failed"
        )));
        assert!(is_daemon_answer(&error("org.tether.Error.NotReady")));
        // No daemon, or one from before the method existed.
        for name in [
            "org.freedesktop.DBus.Error.ServiceUnknown",
            "org.freedesktop.DBus.Error.NameHasNoOwner",
            "org.freedesktop.DBus.Error.UnknownMethod",
            "org.freedesktop.DBus.Error.Spawn.ChildExited",
            "org.freedesktop.DBus.Error.NoReply",
        ] {
            assert!(!is_daemon_answer(&error(name)), "{name}");
        }
        assert!(!is_daemon_answer(&zbus::Error::InvalidReply));
    }

    #[test]
    fn notify_makes_paths_absolute() {
        assert_eq!(absolute_path("/no/such/file"), "/no/such/file");
        let relative = absolute_path("no-such-file");
        assert!(relative.starts_with('/') && relative.ends_with("/no-such-file"));
    }

    #[test]
    fn photo_commands_reject_unknown_kinds() {
        let photos = ["tether-cli", "photos", "a"];
        let save = ["tether-cli", "save-photos", "a", "--to", ".", "--kind"];
        for args in [photos.as_slice(), save.as_slice()] {
            for kind in ["all", "image", "video", "screenshot"] {
                assert!(Cli::try_parse_from(args.iter().copied().chain([kind])).is_ok());
            }
            assert!(Cli::try_parse_from(args.iter().copied().chain(["images"])).is_err());
        }
    }

    #[test]
    fn save_photos_validates_since_before_connecting() {
        let args = ["tether-cli", "save-photos", "a", "--to", ".", "--since"];
        assert!(Cli::try_parse_from(args.into_iter().chain(["2026-02-29"])).is_err());
        assert!(Cli::try_parse_from(args.into_iter().chain(["2024-02-29"])).is_ok());
    }

    #[test]
    fn since_takes_a_date_or_milliseconds() {
        assert_eq!(parse_since("1970-01-01").unwrap(), 0);
        assert_eq!(parse_since("2026-12-14").unwrap(), 1_797_206_400_000);
        assert_eq!(parse_since("2024-02-29").unwrap(), 1_709_164_800_000);
        assert_eq!(parse_since("2000-02-29").unwrap(), 951_782_400_000);
        assert_eq!(parse_since(" 1700000000000 ").unwrap(), 1_700_000_000_000);
        // The date round-trips through the formatter of the listings.
        assert!(fmt_time(parse_since("2025-03-01").unwrap()).starts_with("2025-03-01 00:00"));
        for bad in [
            "",
            "yesterday",
            "2026-13-01",
            "2026-00-10",
            "2026-01-00",
            "2026-02-29",
            "2024-02-30",
            "2100-02-29",
            "2026-04-31",
            "1969-12-31",
            "2026-1",
            "1-2-3-4",
        ] {
            assert!(parse_since(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn pairing_failures_say_what_to_do() {
        let upgrade = pairing_failure("upgrade");
        assert!(upgrade.contains("too old") && upgrade.contains("update"));
        let rate = pairing_failure("rate");
        assert!(rate.contains("too many") && rate.contains("wait"));
        for reason in [
            "user",
            "timeout",
            "mismatch",
            "busy",
            "disconnected",
            "upgrade",
            "rate",
            "",
            "new_reason",
        ] {
            let text = pairing_failure(reason);
            assert!(text.starts_with("pairing failed: "), "{reason}");
            assert!(text.contains("tether-cli qr"), "{reason}");
        }
        assert!(pairing_failure("new_reason").contains("new_reason"));
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(fmt_bytes(0), "0 KiB");
        assert_eq!(fmt_bytes(1), "1 KiB");
        assert_eq!(fmt_bytes(5 << 20), "5.0 MiB");
        assert_eq!(fmt_bytes(3 << 30), "3.0 GiB");
    }

    #[test]
    fn webcam_settings_from_the_command_line() {
        let key = |action: &str, arg: &str| webcam_setting(action, Some(arg)).unwrap().unwrap();
        assert_eq!(
            key("camera", "front"),
            ("camera", Variant::from("front".to_string()))
        );
        assert_eq!(
            key("camera", " 2 "),
            ("camera", Variant::from("2".to_string()))
        );
        assert_eq!(key("rotate", "270"), ("rotation", Variant::from(270u32)));
        assert_eq!(key("rotation", "0"), ("rotation", Variant::from(0u32)));
        assert_eq!(key("flip", "on"), ("flip", Variant::from(true)));
        assert_eq!(key("torch", "off"), ("torch", Variant::from(false)));
        assert_eq!(key("zoom", "2.5"), ("zoom", Variant::from(2.5f64)));
        assert_eq!(key("zoom", "2x"), ("zoom", Variant::from(2.0f64)));
        // Actions that are not settings.
        assert!(webcam_setting("status", None).unwrap().is_none());
        assert!(webcam_setting("explode", Some("now")).unwrap().is_none());
        // Missing or bad values.
        assert!(webcam_setting("camera", None).is_err());
        assert!(webcam_setting("camera", Some(" ")).is_err());
        assert!(webcam_setting("rotate", Some("45")).is_err());
        assert!(webcam_setting("rotate", Some("left")).is_err());
        assert!(webcam_setting("flip", Some("maybe")).is_err());
        assert!(webcam_setting("zoom", Some("0.5")).is_err());
        assert!(webcam_setting("zoom", Some("inf")).is_err());
        assert!(webcam_setting("zoom", None).is_err());
    }

    #[test]
    fn camera_lines() {
        let mut c = Dict::new();
        let mut put = |k: &str, v: Variant<'_>| {
            c.insert(k.to_string(), v.try_into().unwrap());
        };
        put("id", Variant::from("0"));
        put("facing", Variant::from("back"));
        put("sensor_orientation", Variant::from(90u32));
        put(
            "sizes",
            Variant::from(vec![(1920u32, 1080u32), (1280, 720)]),
        );
        put("fps", Variant::from(vec![15u32, 30]));
        put("torch", Variant::from(true));
        put("max_zoom", Variant::from(8.0f64));
        let line = fmt_camera(&c);
        assert!(line.starts_with("0    back"), "{line}");
        assert!(line.contains("1920x1080 1280x720"), "{line}");
        assert!(
            line.contains("15/30 fps") && line.contains("zoom up to 8x"),
            "{line}"
        );
        assert!(line.ends_with("torch"), "{line}");
        assert!(fmt_camera(&Dict::new()).contains("no sizes"));
    }
}
