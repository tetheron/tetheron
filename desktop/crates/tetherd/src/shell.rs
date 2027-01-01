// SPDX-License-Identifier: GPL-3.0-or-later
//! Supervisor of the shell helper (`org.tether.shell.Main`, ADR-0017): one
//! [`Helper`] per linked phone. It owns the 127.0.0.1 listener, the `adb
//! reverse` tunnel and the `adb shell app_process` child, authenticates every
//! connection with the launch token, speaks `shell.proto` on the control
//! connection and hands mirror connections out untouched. The helper is
//! restarted with exponential back-off until [`Helper::stop`].
//!
//! Nothing here knows about D-Bus or Tether devices; the feature layer
//! (`features/enhance.rs`) consumes [`HelperEvent`]s.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use prost::Message;
use tether_proto::v1::shell_envelope::Msg;
use tether_proto::v1::{self as pb};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::adb::{parse_pm_path, sh_quote, AdbBackend, APP_PACKAGE};

/// Largest `ShellEnvelope` frame (shell.proto).
pub const MAX_FRAME: usize = 1024 * 1024;
/// Helper entry point.
pub const HELPER_MAIN: &str = "org.tether.shell.Main";

/// Timing knobs (shortened in tests).
#[derive(Clone, Debug)]
pub struct HelperOptions {
    /// Time the helper has to connect and send `ShellHello`.
    pub hello_timeout: Duration,
    /// Time a request may take.
    pub request_timeout: Duration,
    /// First restart delay.
    pub backoff_min: Duration,
    /// Longest restart delay.
    pub backoff_max: Duration,
    /// A helper that was ready this long resets the back-off.
    pub stable_after: Duration,
}

impl Default for HelperOptions {
    fn default() -> Self {
        Self {
            hello_timeout: Duration::from_secs(20),
            request_timeout: Duration::from_secs(15),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            stable_after: Duration::from_secs(30),
        }
    }
}

/// What the supervisor reports.
#[derive(Clone, Debug)]
pub enum HelperEvent {
    /// A launch attempt began.
    Starting,
    /// `ShellHello` arrived.
    Ready(pb::ShellHello),
    /// The helper is not running; a restart follows after the back-off.
    Down {
        /// Why.
        detail: String,
        /// Whether this run had reached `Ready`.
        was_ready: bool,
    },
    /// The phone's clipboard changed (`ClipboardWatch` is on).
    Clipboard(pb::ShellClipboard),
    /// A mirror ended (the helper's message, or the helper going away).
    MirrorEnded {
        /// Mirror id.
        id: String,
        /// `stopped`, `encoder_error`, `display_removed`, `socket_closed`,
        /// `app_closed`, `helper_exited`.
        reason: String,
    },
    /// The audio capture ended on the phone side (or with the helper).
    AudioEnded {
        /// Audio id.
        id: String,
        /// `stopped`, `capture_error`, `encoder_error`, `socket_closed`,
        /// `helper_exited`.
        reason: String,
    },
    /// The camera capture ended on the phone side (or with the helper).
    CameraEnded {
        /// Camera id.
        id: String,
        /// `stopped`, `camera_disconnected`, `camera_disabled`,
        /// `camera_error`, `encoder_error`, `socket_closed`, `helper_exited`.
        reason: String,
    },
}

/// A running mirror (`Mirrors` on D-Bus).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirrorInfo {
    /// Mirror id.
    pub id: String,
    /// `main` or `app`.
    pub kind: &'static str,
    /// Package of an app mirror (M4.2), else empty.
    pub package: String,
    /// The phone's panel is off for this mirror.
    pub screen_off: bool,
    /// Android display id. The helper reports it only in `MirrorMeta` on
    /// the mirror connection, which the daemon does not read: always 0 here.
    pub display_id: u32,
}

/// Why a helper call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelperError {
    /// No control connection (not started yet, restarting, stopped).
    NotReady,
    /// No answer in time.
    Timeout,
    /// The helper answered `ok = false`; its error text (`code[: detail]`).
    Refused(String),
}

impl std::fmt::Display for HelperError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HelperError::NotReady => write!(f, "the shell helper is not running"),
            HelperError::Timeout => write!(f, "the shell helper did not answer in time"),
            HelperError::Refused(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for HelperError {}

enum Reply {
    Result(pb::ShellResult),
    Grants(pb::GrantResult),
    Cameras(pb::CameraList),
}

#[derive(Default)]
struct Live {
    writer: Option<mpsc::UnboundedSender<pb::ShellEnvelope>>,
    hello: Option<pb::ShellHello>,
    pending: HashMap<String, oneshot::Sender<Reply>>,
    mirror_waiters: HashMap<String, oneshot::Sender<TcpStream>>,
    mirrors: Vec<MirrorInfo>,
    audio_waiters: HashMap<String, oneshot::Sender<TcpStream>>,
    /// The running capture (one at a time).
    audio: Option<String>,
    camera_waiters: HashMap<String, oneshot::Sender<TcpStream>>,
    /// The running camera capture (one at a time).
    camera: Option<String>,
}

struct Shared {
    serial: String,
    opts: HelperOptions,
    live: Mutex<Live>,
    events: mpsc::UnboundedSender<HelperEvent>,
}

impl Shared {
    fn live(&self) -> std::sync::MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn emit(&self, ev: HelperEvent) {
        let _ = self.events.send(ev);
    }
}

/// Handle to one supervised helper.
pub struct Helper {
    shared: Arc<Shared>,
    cancel: CancellationToken,
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Helper {
    /// Start supervising a helper on adb device `serial`.
    pub fn start(
        adb: Arc<dyn AdbBackend>,
        serial: String,
        opts: HelperOptions,
        events: mpsc::UnboundedSender<HelperEvent>,
    ) -> Self {
        let shared = Arc::new(Shared {
            serial,
            opts,
            live: Mutex::new(Live::default()),
            events,
        });
        let cancel = CancellationToken::new();
        tokio::spawn(supervise(adb, shared.clone(), cancel.clone()));
        Self { shared, cancel }
    }

    /// Stop the helper for good (kills the adb child, which closes the
    /// helper's stdin, and removes the tunnel).
    pub fn stop(&self) {
        self.cancel.cancel();
    }

    /// `ShellHello` of the running helper.
    pub fn hello(&self) -> Option<pb::ShellHello> {
        self.shared.live().hello.clone()
    }

    /// Whether the helper said hello and its control connection is up.
    pub fn is_ready(&self) -> bool {
        let live = self.shared.live();
        live.hello.is_some() && live.writer.is_some()
    }

    /// Whether the running helper probed `ability` successfully.
    pub fn has_ability(&self, ability: &str) -> bool {
        self.shared
            .live()
            .hello
            .as_ref()
            .is_some_and(|h| h.abilities.iter().any(|a| a == ability))
    }

    /// Running mirrors.
    pub fn mirrors(&self) -> Vec<MirrorInfo> {
        self.shared.live().mirrors.clone()
    }

    fn send(&self, msg: Msg) -> Result<(), HelperError> {
        let live = self.shared.live();
        if live.hello.is_none() {
            return Err(HelperError::NotReady);
        }
        let writer = live.writer.as_ref().ok_or(HelperError::NotReady)?;
        writer
            .send(pb::ShellEnvelope { msg: Some(msg) })
            .map_err(|_| HelperError::NotReady)
    }

    /// Register for the answer to `request_id`, then send.
    fn send_request(
        &self,
        request_id: &str,
        msg: Msg,
    ) -> Result<oneshot::Receiver<Reply>, HelperError> {
        let (tx, rx) = oneshot::channel();
        self.shared
            .live()
            .pending
            .insert(request_id.to_string(), tx);
        if let Err(e) = self.send(msg) {
            self.shared.live().pending.remove(request_id);
            return Err(e);
        }
        Ok(rx)
    }

    async fn await_reply(
        &self,
        request_id: &str,
        rx: oneshot::Receiver<Reply>,
    ) -> Result<Reply, HelperError> {
        match tokio::time::timeout(self.shared.opts.request_timeout, rx).await {
            Ok(Ok(r)) => Ok(r),
            // Sender dropped: the helper went away.
            Ok(Err(_)) => Err(HelperError::NotReady),
            Err(_) => {
                self.shared.live().pending.remove(request_id);
                Err(HelperError::Timeout)
            }
        }
    }

    /// `MirrorStart`: returns the mirror id and the helper's MIRROR
    /// connection, from which nothing after `ShellConnect` was read.
    /// `start.request_id` and `start.mirror_id` are filled in here.
    pub async fn start_mirror(
        &self,
        mut start: pb::MirrorStart,
    ) -> Result<(String, TcpStream), HelperError> {
        let mirror_id = short_id();
        let request_id = short_id();
        start.mirror_id = mirror_id.clone();
        start.request_id = request_id.clone();
        let info = MirrorInfo {
            id: mirror_id.clone(),
            kind: if start.new_display.is_some() {
                "app"
            } else {
                "main"
            },
            package: start.start_package.clone(),
            // Meaningless for an app's own display.
            screen_off: start.screen_off && start.new_display.is_none(),
            display_id: 0,
        };
        let (stream_tx, stream_rx) = oneshot::channel();
        self.shared
            .live()
            .mirror_waiters
            .insert(mirror_id.clone(), stream_tx);
        let outcome = async {
            let rx = self.send_request(&request_id, Msg::MirrorStart(start))?;
            match self.await_reply(&request_id, rx).await? {
                Reply::Result(r) if r.ok => {}
                Reply::Result(r) => return Err(HelperError::Refused(error_text(&r.error))),
                _ => return Err(HelperError::Refused("internal".into())),
            }
            // The helper connects before it answers; allow for reordering
            // between the two sockets.
            match tokio::time::timeout(self.shared.opts.request_timeout, stream_rx).await {
                Ok(Ok(s)) => Ok(s),
                Ok(Err(_)) => Err(HelperError::NotReady),
                Err(_) => Err(HelperError::Timeout),
            }
        }
        .await;
        match outcome {
            Ok(stream) => {
                let mut live = self.shared.live();
                if live.hello.is_none() {
                    return Err(HelperError::NotReady);
                }
                live.mirrors.push(info);
                Ok((mirror_id, stream))
            }
            Err(e) => {
                self.shared.live().mirror_waiters.remove(&mirror_id);
                if e == HelperError::Timeout {
                    let _ = self.send(Msg::MirrorStop(pb::MirrorStop { mirror_id }));
                }
                Err(e)
            }
        }
    }

    /// `MirrorConfigure` for a running mirror.
    pub fn configure_mirror(&self, cfg: pb::MirrorConfigure) -> Result<(), HelperError> {
        {
            let mut live = self.shared.live();
            let Some(m) = live.mirrors.iter_mut().find(|m| m.id == cfg.mirror_id) else {
                return Err(HelperError::Refused("not_found".into()));
            };
            if cfg.has_screen_off {
                m.screen_off = cfg.screen_off;
            }
        }
        self.send(Msg::MirrorConfigure(cfg))
    }

    /// `MirrorStop`; the mirror is forgotten at once and reported as
    /// `MirrorEnded(id, "stopped")`.
    pub fn stop_mirror(&self, id: &str) -> Result<(), HelperError> {
        let known = {
            let mut live = self.shared.live();
            let before = live.mirrors.len();
            live.mirrors.retain(|m| m.id != id);
            live.mirrors.len() != before
        };
        if !known {
            return Err(HelperError::Refused("not_found".into()));
        }
        let sent = self.send(Msg::MirrorStop(pb::MirrorStop {
            mirror_id: id.to_string(),
        }));
        self.shared.emit(HelperEvent::MirrorEnded {
            id: id.to_string(),
            reason: "stopped".into(),
        });
        sent
    }

    /// `StartApp`: launch `package` on a display (0 = main).
    pub async fn start_app(&self, package: &str, display_id: u32) -> Result<(), HelperError> {
        let request_id = short_id();
        let rx = self.send_request(
            &request_id,
            Msg::StartApp(pb::StartApp {
                request_id: request_id.clone(),
                package: package.to_string(),
                display_id,
            }),
        )?;
        match self.await_reply(&request_id, rx).await? {
            Reply::Result(r) if r.ok => Ok(()),
            Reply::Result(r) => Err(HelperError::Refused(error_text(&r.error))),
            _ => Err(HelperError::Refused("internal".into())),
        }
    }

    /// `AudioStart`: the audio id and the helper's AUDIO connection
    /// (`AudioMeta`, then Opus packets), untouched after `ShellConnect`.
    pub async fn start_audio(
        &self,
        source: pb::AudioSource,
        bitrate: u32,
    ) -> Result<(String, TcpStream), HelperError> {
        let audio_id = short_id();
        let request_id = short_id();
        let (stream_tx, stream_rx) = oneshot::channel();
        self.shared
            .live()
            .audio_waiters
            .insert(audio_id.clone(), stream_tx);
        let outcome = async {
            let rx = self.send_request(
                &request_id,
                Msg::AudioStart(pb::AudioStart {
                    request_id: request_id.clone(),
                    audio_id: audio_id.clone(),
                    source: source as i32,
                    bitrate,
                }),
            )?;
            match self.await_reply(&request_id, rx).await? {
                Reply::Result(r) if r.ok => {}
                Reply::Result(r) => return Err(HelperError::Refused(error_text(&r.error))),
                _ => return Err(HelperError::Refused("internal".into())),
            }
            match tokio::time::timeout(self.shared.opts.request_timeout, stream_rx).await {
                Ok(Ok(s)) => Ok(s),
                Ok(Err(_)) => Err(HelperError::NotReady),
                Err(_) => Err(HelperError::Timeout),
            }
        }
        .await;
        match outcome {
            Ok(stream) => {
                let mut live = self.shared.live();
                if live.hello.is_none() {
                    return Err(HelperError::NotReady);
                }
                live.audio = Some(audio_id.clone());
                Ok((audio_id, stream))
            }
            Err(e) => {
                self.shared.live().audio_waiters.remove(&audio_id);
                if e == HelperError::Timeout {
                    let _ = self.send(Msg::AudioStop(pb::AudioStop { audio_id }));
                }
                Err(e)
            }
        }
    }

    /// `AudioStop` (the helper's `AudioEnded` for it is not reported).
    pub fn stop_audio(&self, id: &str) {
        {
            let mut live = self.shared.live();
            if live.audio.as_deref() == Some(id) {
                live.audio = None;
            }
        }
        let _ = self.send(Msg::AudioStop(pb::AudioStop {
            audio_id: id.to_string(),
        }));
    }

    /// `GrantRequest`: the state of each item after the attempt.
    pub async fn grants(
        &self,
        items: Vec<String>,
        apply: bool,
    ) -> Result<Vec<pb::GrantItem>, HelperError> {
        let request_id = short_id();
        let rx = self.send_request(
            &request_id,
            Msg::GrantRequest(pb::GrantRequest {
                request_id: request_id.clone(),
                items,
                apply,
            }),
        )?;
        match self.await_reply(&request_id, rx).await? {
            Reply::Grants(g) => Ok(g.items),
            Reply::Result(r) if !r.ok => Err(HelperError::Refused(error_text(&r.error))),
            Reply::Result(_) => Ok(Vec::new()),
            Reply::Cameras(_) => Err(HelperError::Refused("internal".into())),
        }
    }

    /// `CameraListRequest`: the phone's cameras (ability `camera`).
    pub async fn list_cameras(&self) -> Result<Vec<pb::CameraInfo>, HelperError> {
        let request_id = short_id();
        let rx = self.send_request(
            &request_id,
            Msg::CameraListRequest(pb::CameraListRequest {
                request_id: request_id.clone(),
            }),
        )?;
        match self.await_reply(&request_id, rx).await? {
            Reply::Cameras(c) => Ok(c.cameras),
            Reply::Result(r) if !r.ok => Err(HelperError::Refused(error_text(&r.error))),
            _ => Err(HelperError::Refused("internal".into())),
        }
    }

    /// `CameraStart`: the camera id and the helper's CAMERA connection
    /// (`CameraMeta`, then video packets), untouched after `ShellConnect`.
    /// `start.request_id` and `start.camera_id` are filled in here.
    pub async fn start_camera(
        &self,
        mut start: pb::CameraStart,
    ) -> Result<(String, TcpStream), HelperError> {
        let camera_id = short_id();
        let request_id = short_id();
        start.camera_id = camera_id.clone();
        start.request_id = request_id.clone();
        let (stream_tx, stream_rx) = oneshot::channel();
        self.shared
            .live()
            .camera_waiters
            .insert(camera_id.clone(), stream_tx);
        let outcome = async {
            let rx = self.send_request(&request_id, Msg::CameraStart(start))?;
            match self.await_reply(&request_id, rx).await? {
                Reply::Result(r) if r.ok => {}
                Reply::Result(r) => return Err(HelperError::Refused(error_text(&r.error))),
                _ => return Err(HelperError::Refused("internal".into())),
            }
            match tokio::time::timeout(self.shared.opts.request_timeout, stream_rx).await {
                Ok(Ok(s)) => Ok(s),
                Ok(Err(_)) => Err(HelperError::NotReady),
                Err(_) => Err(HelperError::Timeout),
            }
        }
        .await;
        match outcome {
            Ok(stream) => {
                let mut live = self.shared.live();
                if live.hello.is_none() {
                    return Err(HelperError::NotReady);
                }
                live.camera = Some(camera_id.clone());
                Ok((camera_id, stream))
            }
            Err(e) => {
                self.shared.live().camera_waiters.remove(&camera_id);
                if e == HelperError::Timeout {
                    let _ = self.send(Msg::CameraStop(pb::CameraStop { camera_id }));
                }
                Err(e)
            }
        }
    }

    /// `CameraConfigure` for the running capture.
    pub fn configure_camera(&self, cfg: pb::CameraConfigure) -> Result<(), HelperError> {
        if self.shared.live().camera.as_deref() != Some(cfg.camera_id.as_str()) {
            return Err(HelperError::Refused("not_found".into()));
        }
        self.send(Msg::CameraConfigure(cfg))
    }

    /// `CameraStop` (the helper's `CameraEnded` for it is not reported).
    pub fn stop_camera(&self, id: &str) {
        {
            let mut live = self.shared.live();
            if live.camera.as_deref() == Some(id) {
                live.camera = None;
            }
        }
        let _ = self.send(Msg::CameraStop(pb::CameraStop {
            camera_id: id.to_string(),
        }));
    }

    /// `DisplayPower{on}`.
    pub async fn display_power(&self, on: bool) -> Result<(), HelperError> {
        let request_id = short_id();
        let rx = self.send_request(
            &request_id,
            Msg::DisplayPower(pb::DisplayPower {
                request_id: request_id.clone(),
                on,
            }),
        )?;
        match self.await_reply(&request_id, rx).await? {
            Reply::Result(r) if r.ok => Ok(()),
            Reply::Result(r) => Err(HelperError::Refused(error_text(&r.error))),
            _ => Err(HelperError::Refused("internal".into())),
        }
    }

    /// `ClipboardWatch{on}`.
    pub fn clipboard_watch(&self, on: bool) -> Result<(), HelperError> {
        self.send(Msg::ClipboardWatch(pb::ClipboardWatch { on }))
    }
}

fn error_text(e: &str) -> String {
    if e.trim().is_empty() {
        "internal".to_string()
    } else {
        e.to_string()
    }
}

fn short_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

/// Random lowercase hex of `bytes` bytes.
pub fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

/// Compare without an early exit on the first differing byte.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Read one `u32` big-endian length + protobuf frame, and nothing more.
pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<pb::ShellEnvelope> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("frame of {len} bytes exceeds 1 MiB"),
        ));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    pb::ShellEnvelope::decode(buf.as_slice())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
}

/// Write one frame.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    w: &mut W,
    env: &pb::ShellEnvelope,
) -> std::io::Result<()> {
    let body = env.encode_to_vec();
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    w.write_all(&out).await?;
    w.flush().await
}

/// The command line that starts the helper (docs/reference/protocol.md "Helper lifecycle").
pub fn helper_command(apk: &str, socket: &str) -> String {
    // `exec` so that the adb shell stream is the helper's own stdin and the
    // helper is the process that ends with it.
    format!(
        "CLASSPATH={} exec app_process / {HELPER_MAIN} {socket}",
        sh_quote(apk)
    )
}

enum RunEnd {
    Cancelled,
    Ended { detail: String, was_ready: bool },
}

async fn supervise(adb: Arc<dyn AdbBackend>, shared: Arc<Shared>, cancel: CancellationToken) {
    let mut backoff = shared.opts.backoff_min;
    loop {
        if cancel.is_cancelled() {
            break;
        }
        shared.emit(HelperEvent::Starting);
        let began = tokio::time::Instant::now();
        let end = run_once(&adb, &shared, &cancel).await;
        // Whatever was in flight is over.
        let (ended, audio, camera): (Vec<MirrorInfo>, Option<String>, Option<String>) = {
            let mut live = shared.live();
            live.writer = None;
            live.hello = None;
            live.pending.clear();
            live.mirror_waiters.clear();
            live.audio_waiters.clear();
            live.camera_waiters.clear();
            (
                std::mem::take(&mut live.mirrors),
                live.audio.take(),
                live.camera.take(),
            )
        };
        if let Some(id) = camera {
            shared.emit(HelperEvent::CameraEnded {
                id,
                reason: "helper_exited".into(),
            });
        }
        if let Some(id) = audio {
            shared.emit(HelperEvent::AudioEnded {
                id,
                reason: "helper_exited".into(),
            });
        }
        for m in ended {
            shared.emit(HelperEvent::MirrorEnded {
                id: m.id,
                reason: "helper_exited".into(),
            });
        }
        match end {
            RunEnd::Cancelled => break,
            RunEnd::Ended { detail, was_ready } => {
                if was_ready && began.elapsed() >= shared.opts.stable_after {
                    backoff = shared.opts.backoff_min;
                }
                info!(
                    "shell helper on {} is down ({detail}); restarting in {} ms",
                    shared.serial,
                    backoff.as_millis()
                );
                shared.emit(HelperEvent::Down { detail, was_ready });
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(shared.opts.backoff_max);
            }
        }
    }
    debug!("shell helper supervisor for {} stopped", shared.serial);
}

enum Accepted {
    Control(TcpStream),
    Mirror(String, TcpStream),
    Audio(String, TcpStream),
    Camera(String, TcpStream),
}

/// Read and check `ShellConnect` on a fresh connection.
async fn handshake(mut stream: TcpStream, token: Arc<String>, tx: mpsc::Sender<Accepted>) {
    let env = match tokio::time::timeout(Duration::from_secs(5), read_frame(&mut stream)).await {
        Ok(Ok(e)) => e,
        Ok(Err(e)) => {
            debug!("helper connection dropped before ShellConnect: {e}");
            return;
        }
        Err(_) => {
            debug!("helper connection sent no ShellConnect in time");
            return;
        }
    };
    let Some(Msg::Connect(c)) = env.msg else {
        warn!("helper connection did not start with ShellConnect; closed");
        return;
    };
    if !constant_time_eq(c.token.as_bytes(), token.as_bytes()) {
        warn!("helper connection with a wrong token; closed");
        return;
    }
    let accepted = match pb::ShellChannel::try_from(c.channel) {
        Ok(pb::ShellChannel::Control) => Accepted::Control(stream),
        Ok(pb::ShellChannel::Mirror) => Accepted::Mirror(c.ref_id, stream),
        Ok(pb::ShellChannel::Audio) => Accepted::Audio(c.ref_id, stream),
        Ok(pb::ShellChannel::Camera) => Accepted::Camera(c.ref_id, stream),
        other => {
            debug!("helper connection for unsupported channel {other:?}; closed");
            return;
        }
    };
    let _ = tx.send(accepted).await;
}

fn fail(detail: impl Into<String>) -> RunEnd {
    RunEnd::Ended {
        detail: detail.into(),
        was_ready: false,
    }
}

async fn run_once(
    adb: &Arc<dyn AdbBackend>,
    shared: &Arc<Shared>,
    cancel: &CancellationToken,
) -> RunEnd {
    let serial = shared.serial.as_str();
    let listener = match TcpListener::bind(("127.0.0.1", 0)).await {
        Ok(l) => l,
        Err(e) => return fail(format!("cannot listen on 127.0.0.1: {e}")),
    };
    let port = match listener.local_addr() {
        Ok(a) => a.port(),
        Err(e) => return fail(format!("listener address: {e}")),
    };
    let socket = format!("tether_{}", random_hex(4));
    let remote = format!("localabstract:{socket}");
    let token = Arc::new(random_hex(32));

    // Everything up to the launch can be interrupted by a stop.
    let setup = async {
        adb.reverse(serial, &remote, &format!("tcp:{port}"))
            .await
            .map_err(|e| format!("adb reverse failed: {e}"))?;
        let out = adb
            .shell(
                serial,
                &format!("pm path {APP_PACKAGE}"),
                Duration::from_secs(15),
            )
            .await
            .map_err(|e| format!("pm path failed: {e}"))?;
        let apk = parse_pm_path(&out)
            .ok_or_else(|| "the Tetheron app is not installed on this adb device".to_string())?;
        let mut proc = adb
            .spawn_shell(serial, &helper_command(&apk, &socket))
            .await
            .map_err(|e| format!("cannot start the helper: {e}"))?;
        let line = format!("{token}\n");
        if let Err(e) = async {
            proc.stdin.write_all(line.as_bytes()).await?;
            proc.stdin.flush().await
        }
        .await
        {
            proc.kill.cancel();
            return Err(format!("cannot write the token to the helper: {e}"));
        }
        Ok(proc)
    };
    let mut proc = tokio::select! {
        _ = cancel.cancelled() => {
            adb.reverse_remove(serial, &remote).await;
            return RunEnd::Cancelled;
        }
        r = setup => match r {
            Ok(p) => p,
            Err(detail) => {
                adb.reverse_remove(serial, &remote).await;
                return fail(detail);
            }
        },
    };
    debug!("helper launched on {serial} ({remote} -> tcp:{port})");

    let (conn_tx, mut conn_rx) = mpsc::channel::<Accepted>(8);
    let accept_token = token.clone();
    let accept_task = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let _ = stream.set_nodelay(true);
                    tokio::spawn(handshake(stream, accept_token.clone(), conn_tx.clone()));
                }
                Err(e) => {
                    warn!("helper listener: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    });

    let (ctl_tx, mut ctl_rx) = mpsc::unbounded_channel::<Option<pb::ShellEnvelope>>();
    let mut io_tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let mut have_control = false;
    let mut was_ready = false;
    let mut last_line = String::new();
    let mut lines_open = true;
    let hello_deadline = tokio::time::sleep(shared.opts.hello_timeout);
    tokio::pin!(hello_deadline);

    let end = loop {
        tokio::select! {
            _ = cancel.cancelled() => break RunEnd::Cancelled,
            line = proc.lines.recv(), if lines_open => match line {
                Some(line) => {
                    debug!("helper[{serial}]: {line}");
                    if !line.trim().is_empty() {
                        last_line = line.trim().chars().take(200).collect();
                    }
                }
                None => lines_open = false,
            },
            exit = &mut proc.exit => {
                // Drain what the process still printed.
                while let Ok(line) = proc.lines.try_recv() {
                    debug!("helper[{serial}]: {line}");
                    if !line.trim().is_empty() {
                        last_line = line.trim().chars().take(200).collect();
                    }
                }
                let exit = exit.unwrap_or_else(|_| "gone".into());
                let detail = if last_line.is_empty() {
                    format!("helper exited ({exit})")
                } else {
                    format!("helper exited ({exit}): {last_line}")
                };
                break RunEnd::Ended { detail, was_ready };
            }
            _ = &mut hello_deadline, if !was_ready => {
                let detail = if last_line.is_empty() {
                    "the helper did not connect in time".to_string()
                } else {
                    format!("the helper did not connect in time: {last_line}")
                };
                break RunEnd::Ended { detail, was_ready };
            }
            conn = conn_rx.recv() => match conn {
                Some(Accepted::Control(stream)) => {
                    if have_control {
                        warn!("second control connection from the helper on {serial}; closed");
                        continue;
                    }
                    have_control = true;
                    let (mut rd, mut wr) = stream.into_split();
                    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<pb::ShellEnvelope>();
                    shared.live().writer = Some(out_tx);
                    io_tasks.push(tokio::spawn(async move {
                        while let Some(env) = out_rx.recv().await {
                            if let Err(e) = write_frame(&mut wr, &env).await {
                                debug!("helper control write: {e}");
                                break;
                            }
                        }
                    }));
                    let tx = ctl_tx.clone();
                    io_tasks.push(tokio::spawn(async move {
                        loop {
                            match read_frame(&mut rd).await {
                                Ok(env) => {
                                    if tx.send(Some(env)).is_err() {
                                        break;
                                    }
                                }
                                Err(e) => {
                                    debug!("helper control read: {e}");
                                    let _ = tx.send(None);
                                    break;
                                }
                            }
                        }
                    }));
                }
                Some(Accepted::Mirror(ref_id, stream)) => {
                    let waiter = shared.live().mirror_waiters.remove(&ref_id);
                    match waiter {
                        Some(w) => {
                            let _ = w.send(stream);
                        }
                        None => warn!("mirror connection for unknown mirror {ref_id}; closed"),
                    }
                }
                Some(Accepted::Audio(ref_id, stream)) => {
                    let waiter = shared.live().audio_waiters.remove(&ref_id);
                    match waiter {
                        Some(w) => {
                            let _ = w.send(stream);
                        }
                        None => warn!("audio connection for unknown capture {ref_id}; closed"),
                    }
                }
                Some(Accepted::Camera(ref_id, stream)) => {
                    let waiter = shared.live().camera_waiters.remove(&ref_id);
                    match waiter {
                        Some(w) => {
                            let _ = w.send(stream);
                        }
                        None => warn!("camera connection for unknown capture {ref_id}; closed"),
                    }
                }
                None => break RunEnd::Ended { detail: "listener closed".into(), was_ready },
            },
            msg = ctl_rx.recv() => match msg {
                Some(Some(env)) => {
                    if on_control(shared, env) {
                        was_ready = true;
                    }
                }
                _ => break RunEnd::Ended {
                    detail: "the helper closed its control connection".into(),
                    was_ready,
                },
            },
        }
    };

    // Tear down: no control connection, no child (closing its stdin stops
    // the helper), no tunnel.
    shared.live().writer = None;
    accept_task.abort();
    for t in io_tasks {
        t.abort();
    }
    proc.kill.cancel();
    drop(proc);
    let adb = adb.clone();
    let serial = serial.to_string();
    tokio::spawn(async move { adb.reverse_remove(&serial, &remote).await });
    end
}

/// Handle one control frame; `true` when it was the `ShellHello`.
fn on_control(shared: &Arc<Shared>, env: pb::ShellEnvelope) -> bool {
    match env.msg {
        Some(Msg::Hello(h)) => {
            info!(
                "shell helper ready on {}: {} {} (Android {}, SDK {}), helper {}, abilities {:?}",
                shared.serial,
                h.manufacturer,
                h.model,
                h.release,
                h.sdk,
                h.helper_version,
                h.abilities
            );
            let first = {
                let mut live = shared.live();
                let first = live.hello.is_none();
                live.hello = Some(h.clone());
                first
            };
            if first {
                shared.emit(HelperEvent::Ready(h));
            }
            return true;
        }
        Some(Msg::Result(r)) => {
            let waiter = shared.live().pending.remove(&r.request_id);
            match waiter {
                Some(w) => {
                    let _ = w.send(Reply::Result(r));
                }
                None => debug!("ShellResult for unknown request {}", r.request_id),
            }
        }
        Some(Msg::GrantResult(g)) => {
            let waiter = shared.live().pending.remove(&g.request_id);
            match waiter {
                Some(w) => {
                    let _ = w.send(Reply::Grants(g));
                }
                None => debug!("GrantResult for unknown request {}", g.request_id),
            }
        }
        Some(Msg::MirrorEnded(m)) => {
            let known = {
                let mut live = shared.live();
                let before = live.mirrors.len();
                live.mirrors.retain(|x| x.id != m.mirror_id);
                live.mirrors.len() != before
            };
            if known {
                shared.emit(HelperEvent::MirrorEnded {
                    id: m.mirror_id,
                    reason: if m.reason.is_empty() {
                        "stopped".into()
                    } else {
                        m.reason
                    },
                });
            }
        }
        Some(Msg::AudioEnded(a)) => {
            let known = {
                let mut live = shared.live();
                if live.audio.as_deref() == Some(a.audio_id.as_str()) {
                    live.audio = None;
                    true
                } else {
                    false
                }
            };
            if known {
                shared.emit(HelperEvent::AudioEnded {
                    id: a.audio_id,
                    reason: if a.reason.is_empty() {
                        "stopped".into()
                    } else {
                        a.reason
                    },
                });
            }
        }
        Some(Msg::CameraList(c)) => {
            let waiter = shared.live().pending.remove(&c.request_id);
            match waiter {
                Some(w) => {
                    let _ = w.send(Reply::Cameras(c));
                }
                None => debug!("CameraList for unknown request {}", c.request_id),
            }
        }
        Some(Msg::CameraEnded(c)) => {
            let known = {
                let mut live = shared.live();
                if live.camera.as_deref() == Some(c.camera_id.as_str()) {
                    live.camera = None;
                    true
                } else {
                    false
                }
            };
            if known {
                shared.emit(HelperEvent::CameraEnded {
                    id: c.camera_id,
                    reason: if c.reason.is_empty() {
                        "stopped".into()
                    } else {
                        c.reason
                    },
                });
            }
        }
        Some(Msg::Clipboard(c)) => shared.emit(HelperEvent::Clipboard(c)),
        // Unknown or daemon-bound messages are ignored (docs/reference/protocol.md).
        _ => {}
    }
    false
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::adb::{AdbError, ShellProcess};
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use tokio::io::{AsyncBufReadExt, BufReader};

    /// Shared knobs and observations of the fake phone.
    #[derive(Default)]
    pub(crate) struct FakePhone {
        /// `tcp:<port>` per reverse socket name.
        pub reverses: Mutex<HashMap<String, u16>>,
        /// Removed reverse names.
        pub removed: Mutex<Vec<String>>,
        /// Helper launches so far.
        pub launches: AtomicU32,
        /// Command lines of the launches.
        pub commands: Mutex<Vec<String>>,
        /// Make the next launch exit right after the hello.
        pub crash_next: AtomicBool,
        /// `pm path` answers nothing (app not installed).
        pub not_installed: AtomicBool,
        /// Bytes the fake helper read from mirror connections.
        pub mirror_input: Mutex<Vec<u8>>,
        /// Grant items that were asked to be applied.
        pub applied: Mutex<Vec<String>>,
        /// Clipboard watch state.
        pub watching: AtomicBool,
        /// Push a clipboard text into the running helper.
        pub clipboard_tx: Mutex<Option<mpsc::UnboundedSender<String>>>,
        /// Abilities announced in the hello (default: the M4.2 set).
        pub abilities: Mutex<Option<Vec<String>>>,
        /// Dropping (or firing) this makes the running helper exit.
        pub kill_tx: Mutex<Option<oneshot::Sender<()>>>,
        /// Make the running helper send this on its control connection.
        pub inject_tx: Mutex<Option<mpsc::UnboundedSender<pb::ShellEnvelope>>>,
        /// `MirrorStart` requests the helper accepted.
        pub mirror_starts: Mutex<Vec<pb::MirrorStart>>,
        /// `(package, display_id)` of `StartApp` requests.
        pub started_apps: Mutex<Vec<(String, u32)>>,
        /// Opus packets the helper sends on an AUDIO connection.
        pub audio_packets: Mutex<Vec<Vec<u8>>>,
        /// `AudioStart` requests seen (source values).
        pub audio_starts: Mutex<Vec<i32>>,
        /// `AudioStop` requests seen.
        pub audio_stops: AtomicU32,
        /// What `CameraListRequest` answers.
        pub cameras: Mutex<Vec<pb::CameraInfo>>,
        /// `(flags, data)` of the video packets sent on a CAMERA connection.
        pub camera_packets: Mutex<Vec<(u8, Vec<u8>)>>,
        /// `CameraStart` requests the helper accepted.
        pub camera_starts: Mutex<Vec<pb::CameraStart>>,
        /// `CameraConfigure` requests seen.
        pub camera_configs: Mutex<Vec<pb::CameraConfigure>>,
        /// `CameraStop` requests seen.
        pub camera_stops: AtomicU32,
    }

    pub(crate) struct FakeAdb(pub Arc<FakePhone>);

    #[async_trait]
    impl AdbBackend for FakeAdb {
        async fn shell(
            &self,
            _serial: &str,
            command: &str,
            _timeout: Duration,
        ) -> Result<String, AdbError> {
            if command.starts_with("pm path") {
                if self.0.not_installed.load(Ordering::SeqCst) {
                    return Ok(String::new());
                }
                return Ok("package:/data/app/~~x==/org.tether.android-y==/base.apk\n".into());
            }
            Ok(String::new())
        }

        async fn reverse(&self, _serial: &str, remote: &str, local: &str) -> Result<(), AdbError> {
            let name = remote
                .strip_prefix("localabstract:")
                .ok_or_else(|| AdbError::Failed("bad remote".into()))?;
            let port = local
                .strip_prefix("tcp:")
                .and_then(|p| p.parse().ok())
                .ok_or_else(|| AdbError::Failed("bad local".into()))?;
            self.0
                .reverses
                .lock()
                .unwrap()
                .insert(name.to_string(), port);
            Ok(())
        }

        async fn reverse_remove(&self, _serial: &str, remote: &str) {
            let name = remote.trim_start_matches("localabstract:").to_string();
            self.0.reverses.lock().unwrap().remove(&name);
            self.0.removed.lock().unwrap().push(name);
        }

        async fn spawn_shell(
            &self,
            _serial: &str,
            command: &str,
        ) -> Result<ShellProcess, AdbError> {
            self.0.launches.fetch_add(1, Ordering::SeqCst);
            self.0.commands.lock().unwrap().push(command.to_string());
            let socket = command
                .split_whitespace()
                .last()
                .unwrap_or_default()
                .to_string();
            let port = *self
                .0
                .reverses
                .lock()
                .unwrap()
                .get(&socket)
                .ok_or_else(|| AdbError::Failed("no reverse for the socket".into()))?;
            let (stdin_w, stdin_r) = tokio::io::duplex(1024);
            let (line_tx, lines) = mpsc::unbounded_channel();
            let (exit_tx, exit) = oneshot::channel();
            let kill = CancellationToken::new();
            let phone = self.0.clone();
            let killed = kill.clone();
            tokio::spawn(async move {
                let _ = line_tx.send("fake helper starting".to_string());
                let why = tokio::select! {
                    _ = killed.cancelled() => "killed".to_string(),
                    why = fake_helper(phone, port, stdin_r) => why,
                };
                let _ = line_tx.send(format!("fake helper leaving: {why}"));
                let _ = exit_tx.send("exit code 0".to_string());
            });
            Ok(ShellProcess {
                stdin: Box::new(stdin_w),
                lines,
                exit,
                kill,
            })
        }
    }

    fn env(msg: Msg) -> pb::ShellEnvelope {
        pb::ShellEnvelope { msg: Some(msg) }
    }

    async fn write_record(s: &mut TcpStream, kind: u8, payload: &[u8]) {
        let mut out = vec![kind];
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(payload);
        s.write_all(&out).await.unwrap();
    }

    pub(crate) const FAKE_VIDEO: &[u8] = &[0, 0, 0, 0, 0, 0, 0, 42, 0b11, 0, 0, 0, 1, 0x67];

    /// A helper that speaks shell.proto like the real one; returns why it left.
    async fn fake_helper(
        phone: Arc<FakePhone>,
        port: u16,
        stdin: tokio::io::DuplexStream,
    ) -> String {
        let mut stdin = BufReader::new(stdin);
        let mut token = String::new();
        if stdin.read_line(&mut token).await.unwrap_or(0) == 0 {
            return "no token".into();
        }
        let token = token.trim().to_string();
        // A connection with a wrong token must be refused and must not disturb the rest.
        if let Ok(mut bad) = TcpStream::connect(("127.0.0.1", port)).await {
            let _ = write_frame(
                &mut bad,
                &env(Msg::Connect(pb::ShellConnect {
                    token: "wrong".into(),
                    channel: pb::ShellChannel::Control as i32,
                    ref_id: String::new(),
                })),
            )
            .await;
        }
        let Ok(mut ctl) = TcpStream::connect(("127.0.0.1", port)).await else {
            return "cannot connect".into();
        };
        write_frame(
            &mut ctl,
            &env(Msg::Connect(pb::ShellConnect {
                token: token.clone(),
                channel: pb::ShellChannel::Control as i32,
                ref_id: String::new(),
            })),
        )
        .await
        .unwrap();
        let abilities = phone.abilities.lock().unwrap().clone().unwrap_or_else(|| {
            [
                "mirror.main",
                "mirror.input",
                "mirror.screen_off",
                "clipboard",
                "grants",
                "display.new",
                "apps.start",
                "audio.output",
                "audio.playback",
                "camera",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect()
        });
        write_frame(
            &mut ctl,
            &env(Msg::Hello(pb::ShellHello {
                protocol: 1,
                helper_version: 400,
                sdk: 35,
                release: "15".into(),
                manufacturer: "samsung".into(),
                model: "SM-A556E".into(),
                abilities,
                display_width: 1080,
                display_height: 2340,
                display_rotation: 0,
                display_dpi: 450,
            })),
        )
        .await
        .unwrap();
        if phone.crash_next.swap(false, Ordering::SeqCst) {
            // Long enough for the hello to be read before the exit is seen.
            tokio::time::sleep(Duration::from_millis(150)).await;
            return "crash requested".into();
        }
        let (clip_tx, mut clip_rx) = mpsc::unbounded_channel::<String>();
        *phone.clipboard_tx.lock().unwrap() = Some(clip_tx);
        let (kill_tx, mut kill_rx) = oneshot::channel::<()>();
        *phone.kill_tx.lock().unwrap() = Some(kill_tx);
        let (inject_tx, mut inject_rx) = mpsc::unbounded_channel::<pb::ShellEnvelope>();
        *phone.inject_tx.lock().unwrap() = Some(inject_tx);
        let mut main_mirror: Option<String> = None;
        let mut resizers: HashMap<String, mpsc::UnboundedSender<(u32, u32)>> = HashMap::new();
        let mut audio: Option<(String, oneshot::Sender<()>)> = None;
        let mut camera: Option<(String, oneshot::Sender<()>)> = None;
        let (mut rd, mut wr) = ctl.into_split();
        let mut closed = [0u8; 1];
        loop {
            tokio::select! {
                // stdin closing is the stop signal.
                n = stdin.read(&mut closed) => {
                    if n.unwrap_or(0) == 0 {
                        return "stdin closed".into();
                    }
                }
                _ = &mut kill_rx => return "killed by the test".into(),
                injected = inject_rx.recv() => {
                    if let Some(e) = injected {
                        if let Some(Msg::MirrorEnded(m)) = &e.msg {
                            resizers.remove(&m.mirror_id);
                            if main_mirror.as_deref() == Some(m.mirror_id.as_str()) {
                                main_mirror = None;
                            }
                        }
                        // The phone ended the capture itself.
                        if let Some(Msg::CameraEnded(c)) = &e.msg {
                            if camera.as_ref().is_some_and(|(id, _)| *id == c.camera_id) {
                                camera = None;
                            }
                        }
                        write_frame(&mut wr, &e).await.unwrap();
                    }
                }
                text = clip_rx.recv() => {
                    if let Some(text) = text {
                        if phone.watching.load(Ordering::SeqCst) {
                            write_frame(&mut wr, &env(Msg::Clipboard(pb::ShellClipboard { text, ts_ms: 7 }))).await.unwrap();
                        }
                    }
                }
                frame = read_frame(&mut rd) => {
                    let Ok(frame) = frame else {
                        return "control closed".into();
                    };
                    match frame.msg {
                        Some(Msg::MirrorStart(m)) => {
                            if m.max_size == 13 {
                                write_frame(&mut wr, &env(Msg::Result(pb::ShellResult {
                                    request_id: m.request_id,
                                    ok: false,
                                    error: "encoder_error: no encoder".into(),
                                }))).await.unwrap();
                                continue;
                            }
                            // One mirror of the main display; any number of app displays.
                            if m.new_display.is_none() {
                                if main_mirror.is_some() {
                                    write_frame(&mut wr, &env(Msg::Result(pb::ShellResult {
                                        request_id: m.request_id,
                                        ok: false,
                                        error: "busy".into(),
                                    }))).await.unwrap();
                                    continue;
                                }
                                main_mirror = Some(m.mirror_id.clone());
                            }
                            phone.mirror_starts.lock().unwrap().push(m.clone());
                            let (size_tx, mut size_rx) = mpsc::unbounded_channel::<(u32, u32)>();
                            resizers.insert(m.mirror_id.clone(), size_tx);
                            let (w, h, display_id) = match &m.new_display {
                                Some(d) => (d.width, d.height, 7),
                                None => (1080, 2340, 0),
                            };
                            let mut ms = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                            write_frame(&mut ms, &env(Msg::Connect(pb::ShellConnect {
                                token: token.clone(),
                                channel: pb::ShellChannel::Mirror as i32,
                                ref_id: m.mirror_id.clone(),
                            }))).await.unwrap();
                            let meta = pb::MirrorMeta {
                                codec: pb::VideoCodec::H264 as i32,
                                width: w,
                                height: h,
                                rotation: 0,
                                display_id,
                            };
                            write_record(&mut ms, 1, &meta.encode_to_vec()).await;
                            write_record(&mut ms, 2, FAKE_VIDEO).await;
                            write_frame(&mut wr, &env(Msg::Result(pb::ShellResult {
                                request_id: m.request_id,
                                ok: true,
                                error: String::new(),
                            }))).await.unwrap();
                            // Collect what the desktop writes (input events).
                            let phone = phone.clone();
                            tokio::spawn(async move {
                                let mut buf = [0u8; 256];
                                loop {
                                    tokio::select! {
                                        n = ms.read(&mut buf) => match n {
                                            Ok(n) if n > 0 => phone.mirror_input.lock().unwrap().extend_from_slice(&buf[..n]),
                                            _ => break,
                                        },
                                        size = size_rx.recv() => match size {
                                            // A resize restarts the stream with a new MirrorMeta.
                                            Some((w, h)) => {
                                                let meta = pb::MirrorMeta {
                                                    codec: pb::VideoCodec::H264 as i32,
                                                    width: w,
                                                    height: h,
                                                    rotation: 0,
                                                    display_id,
                                                };
                                                write_record(&mut ms, 1, &meta.encode_to_vec()).await;
                                            }
                                            None => break,
                                        },
                                    }
                                }
                            });
                        }
                        Some(Msg::StartApp(a)) => {
                            let ok = a.package != "org.example.missing";
                            if ok {
                                phone.started_apps.lock().unwrap().push((a.package.clone(), a.display_id));
                            }
                            write_frame(&mut wr, &env(Msg::Result(pb::ShellResult {
                                request_id: a.request_id,
                                ok,
                                error: if ok { String::new() } else { "not_found".into() },
                            }))).await.unwrap();
                        }
                        Some(Msg::AudioStart(a)) => {
                            if audio.is_some() {
                                write_frame(&mut wr, &env(Msg::Result(pb::ShellResult {
                                    request_id: a.request_id,
                                    ok: false,
                                    error: "busy".into(),
                                }))).await.unwrap();
                                continue;
                            }
                            phone.audio_starts.lock().unwrap().push(a.source);
                            let mut conn = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                            write_frame(&mut conn, &env(Msg::Connect(pb::ShellConnect {
                                token: token.clone(),
                                channel: pb::ShellChannel::Audio as i32,
                                ref_id: a.audio_id.clone(),
                            }))).await.unwrap();
                            let source = if a.source == pb::AudioSource::Unspecified as i32 {
                                pb::AudioSource::Output as i32
                            } else {
                                a.source
                            };
                            let meta = pb::AudioMeta {
                                codec: "opus".into(),
                                sample_rate: 48000,
                                channels: 2,
                                source,
                            };
                            write_record(&mut conn, 1, &meta.encode_to_vec()).await;
                            // Codec config first, then the packets, 20 ms apart.
                            let mut head = vec![0u8; 8];
                            head.push(1);
                            head.extend_from_slice(b"OpusHead\x01\x02\x38\x01\x80\xbb\x00\x00\x00\x00\x00");
                            write_record(&mut conn, 2, &head).await;
                            let packets = phone.audio_packets.lock().unwrap().clone();
                            for (i, p) in packets.iter().enumerate() {
                                let mut rec = (i as u64 * 20_000).to_be_bytes().to_vec();
                                rec.push(0);
                                rec.extend_from_slice(p);
                                write_record(&mut conn, 2, &rec).await;
                            }
                            write_frame(&mut wr, &env(Msg::Result(pb::ShellResult {
                                request_id: a.request_id,
                                ok: true,
                                error: String::new(),
                            }))).await.unwrap();
                            // Hold the connection until AudioStop.
                            let (stop_tx, stop_rx) = oneshot::channel::<()>();
                            audio = Some((a.audio_id, stop_tx));
                            tokio::spawn(async move {
                                let _ = stop_rx.await;
                                drop(conn);
                            });
                        }
                        Some(Msg::AudioStop(a)) => {
                            phone.audio_stops.fetch_add(1, Ordering::SeqCst);
                            if audio.as_ref().is_some_and(|(id, _)| *id == a.audio_id) {
                                audio = None;
                                write_frame(&mut wr, &env(Msg::AudioEnded(pb::AudioEnded {
                                    audio_id: a.audio_id,
                                    reason: "stopped".into(),
                                }))).await.unwrap();
                            }
                        }
                        Some(Msg::CameraListRequest(c)) => {
                            let cameras = phone.cameras.lock().unwrap().clone();
                            write_frame(&mut wr, &env(Msg::CameraList(pb::CameraList {
                                request_id: c.request_id,
                                cameras,
                            }))).await.unwrap();
                        }
                        Some(Msg::CameraStart(c)) => {
                            let refuse = if camera.is_some() {
                                Some("busy")
                            } else if c.device_camera == "disabled" {
                                Some("camera_disabled: privacy switch")
                            } else {
                                None
                            };
                            if let Some(error) = refuse {
                                write_frame(&mut wr, &env(Msg::Result(pb::ShellResult {
                                    request_id: c.request_id,
                                    ok: false,
                                    error: error.into(),
                                }))).await.unwrap();
                                continue;
                            }
                            phone.camera_starts.lock().unwrap().push(c.clone());
                            let mut conn = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                            write_frame(&mut conn, &env(Msg::Connect(pb::ShellConnect {
                                token: token.clone(),
                                channel: pb::ShellChannel::Camera as i32,
                                ref_id: c.camera_id.clone(),
                            }))).await.unwrap();
                            // The camera the request names, at the size asked for.
                            let front = c.facing == pb::CameraFacing::Front as i32;
                            let meta = pb::CameraMeta {
                                codec: pb::VideoCodec::H264 as i32,
                                width: c.width,
                                height: c.height,
                                fps: c.fps,
                                device_camera: if !c.device_camera.is_empty() {
                                    c.device_camera.clone()
                                } else if front {
                                    "1".into()
                                } else {
                                    "0".into()
                                },
                                facing: if front {
                                    pb::CameraFacing::Front as i32
                                } else {
                                    pb::CameraFacing::Back as i32
                                },
                                sensor_orientation: if front { 270 } else { 90 },
                            };
                            write_record(&mut conn, 1, &meta.encode_to_vec()).await;
                            let packets = phone.camera_packets.lock().unwrap().clone();
                            for (i, (flags, data)) in packets.iter().enumerate() {
                                let mut rec = (i as u64 * 33_333).to_be_bytes().to_vec();
                                rec.push(*flags);
                                rec.extend_from_slice(data);
                                write_record(&mut conn, 2, &rec).await;
                            }
                            write_frame(&mut wr, &env(Msg::Result(pb::ShellResult {
                                request_id: c.request_id,
                                ok: true,
                                error: String::new(),
                            }))).await.unwrap();
                            // Hold the connection until CameraStop.
                            let (stop_tx, stop_rx) = oneshot::channel::<()>();
                            camera = Some((c.camera_id, stop_tx));
                            tokio::spawn(async move {
                                let _ = stop_rx.await;
                                drop(conn);
                            });
                        }
                        Some(Msg::CameraConfigure(c)) => {
                            phone.camera_configs.lock().unwrap().push(c);
                        }
                        Some(Msg::CameraStop(c)) => {
                            phone.camera_stops.fetch_add(1, Ordering::SeqCst);
                            if camera.as_ref().is_some_and(|(id, _)| *id == c.camera_id) {
                                camera = None;
                                write_frame(&mut wr, &env(Msg::CameraEnded(pb::CameraEnded {
                                    camera_id: c.camera_id,
                                    reason: "stopped".into(),
                                }))).await.unwrap();
                            }
                        }
                        Some(Msg::MirrorStop(m)) => {
                            resizers.remove(&m.mirror_id);
                            if main_mirror.as_deref() == Some(m.mirror_id.as_str()) {
                                main_mirror = None;
                            }
                            write_frame(&mut wr, &env(Msg::MirrorEnded(pb::MirrorEnded {
                                mirror_id: m.mirror_id,
                                reason: "stopped".into(),
                            }))).await.unwrap();
                        }
                        Some(Msg::MirrorConfigure(m)) => {
                            if let (Some(r), Some(tx)) = (&m.resize, resizers.get(&m.mirror_id)) {
                                let _ = tx.send((r.width, r.height));
                            }
                            if m.request_keyframe {
                                resizers.remove(&m.mirror_id);
                                if main_mirror.as_deref() == Some(m.mirror_id.as_str()) {
                                    main_mirror = None;
                                }
                                // Stands in for "the phone ended it".
                                write_frame(&mut wr, &env(Msg::MirrorEnded(pb::MirrorEnded {
                                    mirror_id: m.mirror_id,
                                    reason: "display_removed".into(),
                                }))).await.unwrap();
                            }
                        }
                        Some(Msg::GrantRequest(g)) => {
                            let names: Vec<String> = if g.items.is_empty() {
                                vec!["notification_listener".into(), "read_logs".into(), "write_secure_settings".into()]
                            } else {
                                g.items.clone()
                            };
                            if g.apply {
                                phone.applied.lock().unwrap().extend(names.iter().cloned());
                            }
                            let applied = phone.applied.lock().unwrap().clone();
                            let items = names.into_iter().map(|name| {
                                let known = name != "bogus";
                                let granted = known && applied.contains(&name);
                                pb::GrantItem {
                                    detail: if !known { "unknown_item".into() } else { String::new() },
                                    name,
                                    granted,
                                }
                            }).collect();
                            write_frame(&mut wr, &env(Msg::GrantResult(pb::GrantResult {
                                request_id: g.request_id,
                                items,
                            }))).await.unwrap();
                        }
                        Some(Msg::DisplayPower(d)) => {
                            write_frame(&mut wr, &env(Msg::Result(pb::ShellResult {
                                request_id: d.request_id,
                                ok: d.on,
                                error: if d.on { String::new() } else { "unsupported".into() },
                            }))).await.unwrap();
                        }
                        Some(Msg::ClipboardWatch(w)) => {
                            phone.watching.store(w.on, Ordering::SeqCst);
                            if w.on {
                                write_frame(&mut wr, &env(Msg::Clipboard(pb::ShellClipboard {
                                    text: "from the phone".into(),
                                    ts_ms: 5,
                                }))).await.unwrap();
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    pub(crate) fn fast_options() -> HelperOptions {
        HelperOptions {
            hello_timeout: Duration::from_secs(3),
            request_timeout: Duration::from_secs(3),
            backoff_min: Duration::from_millis(50),
            backoff_max: Duration::from_millis(400),
            stable_after: Duration::from_secs(30),
        }
    }

    async fn next(rx: &mut mpsc::UnboundedReceiver<HelperEvent>) -> HelperEvent {
        tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("helper event in time")
            .expect("event channel open")
    }

    async fn wait_ready(rx: &mut mpsc::UnboundedReceiver<HelperEvent>) -> pb::ShellHello {
        loop {
            if let HelperEvent::Ready(h) = next(rx).await {
                return h;
            }
        }
    }

    async fn read_record(s: &mut TcpStream) -> (u8, Vec<u8>) {
        let mut head = [0u8; 5];
        s.read_exact(&mut head).await.unwrap();
        let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
        let mut payload = vec![0u8; len];
        s.read_exact(&mut payload).await.unwrap();
        (head[0], payload)
    }

    #[tokio::test]
    async fn fake_helper_end_to_end() {
        let phone = Arc::new(FakePhone::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let helper = Helper::start(
            Arc::new(FakeAdb(phone.clone())),
            "FAKE1".into(),
            fast_options(),
            tx,
        );
        assert!(matches!(next(&mut rx).await, HelperEvent::Starting));
        assert!(!helper.is_ready());
        assert_eq!(
            helper.grants(vec![], false).await.unwrap_err(),
            HelperError::NotReady
        );
        let hello = wait_ready(&mut rx).await;
        assert_eq!(hello.model, "SM-A556E");
        assert!(helper.is_ready());
        assert!(helper.has_ability("mirror.main"));
        assert!(!helper.has_ability("hologram"));
        // Launch command and tunnel are as documented.
        let cmd = phone.commands.lock().unwrap()[0].clone();
        assert!(
            cmd.starts_with("CLASSPATH='/data/app/~~x==/org.tether.android-y==/base.apk' exec app_process / org.tether.shell.Main tether_"),
            "{cmd}"
        );
        assert_eq!(phone.reverses.lock().unwrap().len(), 1);

        // Mirror: the socket carries MirrorMeta and the video record untouched.
        let (id, mut stream) = helper
            .start_mirror(pb::MirrorStart {
                screen_off: true,
                stay_awake: true,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            helper.mirrors(),
            vec![MirrorInfo {
                id: id.clone(),
                kind: "main",
                package: String::new(),
                screen_off: true,
                display_id: 0,
            }]
        );
        let (kind, payload) = read_record(&mut stream).await;
        assert_eq!(kind, 1);
        let meta = pb::MirrorMeta::decode(payload.as_slice()).unwrap();
        assert_eq!((meta.width, meta.height), (1080, 2340));
        let (kind, payload) = read_record(&mut stream).await;
        assert_eq!(kind, 2);
        assert_eq!(payload, FAKE_VIDEO);
        // Input goes straight to the helper.
        stream
            .write_all(&[3, 0, 0, 0, 2, 0xAA, 0xBB])
            .await
            .unwrap();
        for _ in 0..100 {
            if phone.mirror_input.lock().unwrap().len() == 7 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            *phone.mirror_input.lock().unwrap(),
            vec![3, 0, 0, 0, 2, 0xAA, 0xBB]
        );

        // Configure is tracked; a refused start reports the helper's code.
        helper
            .configure_mirror(pb::MirrorConfigure {
                mirror_id: id.clone(),
                has_screen_off: true,
                screen_off: false,
                ..Default::default()
            })
            .unwrap();
        assert!(!helper.mirrors()[0].screen_off);
        assert_eq!(
            helper
                .configure_mirror(pb::MirrorConfigure {
                    mirror_id: "nope".into(),
                    ..Default::default()
                })
                .unwrap_err(),
            HelperError::Refused("not_found".into())
        );
        assert_eq!(
            helper
                .start_mirror(pb::MirrorStart {
                    max_size: 13,
                    ..Default::default()
                })
                .await
                .unwrap_err(),
            HelperError::Refused("encoder_error: no encoder".into())
        );
        assert_eq!(helper.mirrors().len(), 1);

        // StopMirror: reported once, although the helper also says MirrorEnded.
        helper.stop_mirror(&id).unwrap();
        match next(&mut rx).await {
            HelperEvent::MirrorEnded { id: ended, reason } => {
                assert_eq!(ended, id);
                assert_eq!(reason, "stopped");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(helper.mirrors().is_empty());
        assert!(helper.stop_mirror(&id).is_err());

        // A mirror the phone ends.
        let (id2, _stream2) = helper
            .start_mirror(pb::MirrorStart::default())
            .await
            .unwrap();
        helper
            .configure_mirror(pb::MirrorConfigure {
                mirror_id: id2.clone(),
                request_keyframe: true,
                ..Default::default()
            })
            .unwrap();
        match next(&mut rx).await {
            HelperEvent::MirrorEnded { id: ended, reason } => {
                assert_eq!(ended, id2);
                assert_eq!(reason, "display_removed");
            }
            other => panic!("unexpected {other:?}"),
        }

        // Grants.
        let before = helper.grants(vec![], false).await.unwrap();
        assert_eq!(before.len(), 3);
        assert!(before.iter().all(|g| !g.granted));
        let after = helper
            .grants(vec!["read_logs".into(), "bogus".into()], true)
            .await
            .unwrap();
        assert_eq!(after.len(), 2);
        assert!(after[0].granted);
        assert!(!after[1].granted);
        assert_eq!(after[1].detail, "unknown_item");

        // Display power: ok and refused.
        helper.display_power(true).await.unwrap();
        assert_eq!(
            helper.display_power(false).await.unwrap_err(),
            HelperError::Refused("unsupported".into())
        );

        // Clipboard watch.
        helper.clipboard_watch(true).unwrap();
        match next(&mut rx).await {
            HelperEvent::Clipboard(c) => assert_eq!(c.text, "from the phone"),
            other => panic!("unexpected {other:?}"),
        }

        // Stop: the child's stdin closes, the tunnel is removed.
        helper.stop();
        for _ in 0..100 {
            if !phone.removed.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(phone.removed.lock().unwrap().len(), 1);
        assert!(phone.reverses.lock().unwrap().is_empty());
        assert!(!helper.is_ready());
        assert_eq!(phone.launches.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn helper_restarts_with_backoff_and_ends_mirrors() {
        let phone = Arc::new(FakePhone::default());
        phone.crash_next.store(true, Ordering::SeqCst);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let helper = Helper::start(
            Arc::new(FakeAdb(phone.clone())),
            "FAKE2".into(),
            fast_options(),
            tx,
        );
        // First launch says hello and dies.
        wait_ready(&mut rx).await;
        loop {
            match next(&mut rx).await {
                HelperEvent::Down { detail, was_ready } => {
                    assert!(was_ready);
                    assert!(!detail.is_empty());
                    break;
                }
                HelperEvent::Starting | HelperEvent::Ready(_) => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        // Second launch stays.
        wait_ready(&mut rx).await;
        assert_eq!(phone.launches.load(Ordering::SeqCst), 2);
        let (id, mut stream) = helper
            .start_mirror(pb::MirrorStart::default())
            .await
            .unwrap();
        // Stopping the helper ends its mirrors.
        drop(helper);
        match next(&mut rx).await {
            HelperEvent::MirrorEnded { id: ended, reason } => {
                assert_eq!(ended, id);
                assert_eq!(reason, "helper_exited");
            }
            other => panic!("unexpected {other:?}"),
        }
        // The mirror socket still delivers what was written before the end.
        let (kind, _) = read_record(&mut stream).await;
        assert_eq!(kind, 1);
    }

    #[tokio::test]
    async fn start_failures_are_reported_and_retried() {
        let phone = Arc::new(FakePhone::default());
        phone.not_installed.store(true, Ordering::SeqCst);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let helper = Helper::start(
            Arc::new(FakeAdb(phone.clone())),
            "FAKE3".into(),
            fast_options(),
            tx,
        );
        assert!(matches!(next(&mut rx).await, HelperEvent::Starting));
        match next(&mut rx).await {
            HelperEvent::Down { detail, was_ready } => {
                assert!(!was_ready);
                assert!(detail.contains("not installed"), "{detail}");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(phone.launches.load(Ordering::SeqCst), 0);
        // The tunnel of the failed attempt is gone.
        assert!(phone.reverses.lock().unwrap().is_empty());
        // Installing the app lets a later attempt through.
        phone.not_installed.store(false, Ordering::SeqCst);
        wait_ready(&mut rx).await;
        assert!(helper.is_ready());
    }

    async fn read_meta(s: &mut TcpStream) -> pb::MirrorMeta {
        let (kind, payload) = read_record(s).await;
        assert_eq!(kind, 1);
        pb::MirrorMeta::decode(payload.as_slice()).unwrap()
    }

    #[tokio::test]
    async fn several_mirrors_app_windows_and_start_app() {
        let phone = Arc::new(FakePhone::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let helper = Helper::start(
            Arc::new(FakeAdb(phone.clone())),
            "FAKE4".into(),
            fast_options(),
            tx,
        );
        wait_ready(&mut rx).await;
        assert!(helper.has_ability("display.new") && helper.has_ability("apps.start"));

        // The main display and two apps, each on its own connection.
        let (main_id, mut main) = helper
            .start_mirror(pb::MirrorStart::default())
            .await
            .unwrap();
        let app_start = |package: &str, w: u32, h: u32| pb::MirrorStart {
            new_display: Some(pb::NewDisplay {
                width: w,
                height: h,
                dpi: 0,
            }),
            start_package: package.into(),
            // Ignored for app mirrors.
            screen_off: true,
            ..Default::default()
        };
        let (notes_id, mut notes) = helper
            .start_mirror(app_start("org.example.notes", 1080, 1920))
            .await
            .unwrap();
        let (maps_id, mut maps) = helper
            .start_mirror(app_start("org.example.maps", 800, 600))
            .await
            .unwrap();
        let m = read_meta(&mut main).await;
        assert_eq!((m.width, m.height, m.display_id), (1080, 2340, 0));
        let m = read_meta(&mut notes).await;
        assert_eq!((m.width, m.height, m.display_id), (1080, 1920, 7));
        let m = read_meta(&mut maps).await;
        assert_eq!((m.width, m.height), (800, 600));
        let mirrors = helper.mirrors();
        assert_eq!(mirrors.len(), 3);
        assert_eq!(
            mirrors
                .iter()
                .map(|m| (m.id.as_str(), m.kind, m.package.as_str(), m.screen_off))
                .collect::<Vec<_>>(),
            vec![
                (main_id.as_str(), "main", "", false),
                (notes_id.as_str(), "app", "org.example.notes", false),
                (maps_id.as_str(), "app", "org.example.maps", false),
            ]
        );
        let sent = phone.mirror_starts.lock().unwrap().clone();
        assert_eq!(sent[1].start_package, "org.example.notes");
        assert_eq!(sent[1].new_display.as_ref().unwrap().height, 1920);

        // A second mirror of the main display is refused; the others stay.
        assert_eq!(
            helper
                .start_mirror(pb::MirrorStart::default())
                .await
                .unwrap_err(),
            HelperError::Refused("busy".into())
        );
        assert_eq!(helper.mirrors().len(), 3);

        // Resize an app display: a new MirrorMeta on that connection only.
        helper
            .configure_mirror(pb::MirrorConfigure {
                mirror_id: notes_id.clone(),
                resize: Some(pb::NewDisplay {
                    width: 1280,
                    height: 720,
                    dpi: 0,
                }),
                ..Default::default()
            })
            .unwrap();
        // The video record of the first stream, then the new meta.
        let (kind, _) = read_record(&mut notes).await;
        assert_eq!(kind, 2);
        let m = read_meta(&mut notes).await;
        assert_eq!((m.width, m.height), (1280, 720));

        // The app's last task went away.
        phone
            .inject_tx
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(env(Msg::MirrorEnded(pb::MirrorEnded {
                mirror_id: maps_id.clone(),
                reason: "app_closed".into(),
            })))
            .unwrap();
        match next(&mut rx).await {
            HelperEvent::MirrorEnded { id, reason } => {
                assert_eq!(id, maps_id);
                assert_eq!(reason, "app_closed");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(helper.mirrors().len(), 2);

        // StartApp on the main display.
        helper.start_app("org.example.notes", 0).await.unwrap();
        assert_eq!(
            *phone.started_apps.lock().unwrap(),
            vec![("org.example.notes".to_string(), 0)]
        );
        assert_eq!(
            helper
                .start_app("org.example.missing", 0)
                .await
                .unwrap_err(),
            HelperError::Refused("not_found".into())
        );

        // Stopping one leaves the other running.
        helper.stop_mirror(&main_id).unwrap();
        assert!(
            matches!(next(&mut rx).await, HelperEvent::MirrorEnded { id, .. } if id == main_id)
        );
        assert_eq!(helper.mirrors().len(), 1);
        assert_eq!(helper.mirrors()[0].id, notes_id);
    }

    async fn read_audio_record(s: &mut TcpStream) -> (u8, Vec<u8>) {
        read_record(s).await
    }

    #[tokio::test]
    async fn audio_connection_start_stop_and_helper_exit() {
        let phone = Arc::new(FakePhone::default());
        *phone.audio_packets.lock().unwrap() = vec![vec![0xfc, 1, 2, 3], vec![0xfc, 4, 5]];
        let (tx, mut rx) = mpsc::unbounded_channel();
        let helper = Helper::start(
            Arc::new(FakeAdb(phone.clone())),
            "FAKE5".into(),
            fast_options(),
            tx,
        );
        wait_ready(&mut rx).await;
        let (id, mut stream) = helper
            .start_audio(pb::AudioSource::Playback, 0)
            .await
            .unwrap();
        assert_eq!(
            *phone.audio_starts.lock().unwrap(),
            vec![pb::AudioSource::Playback as i32]
        );
        // AudioMeta, the codec config, then the packets: nothing was consumed.
        let (kind, payload) = read_audio_record(&mut stream).await;
        assert_eq!(kind, 1);
        let meta = pb::AudioMeta::decode(payload.as_slice()).unwrap();
        assert_eq!(meta.codec, "opus");
        assert_eq!((meta.sample_rate, meta.channels), (48000, 2));
        assert_eq!(meta.source, pb::AudioSource::Playback as i32);
        let (kind, payload) = read_audio_record(&mut stream).await;
        assert_eq!(kind, 2);
        assert_eq!(payload[8], 1);
        assert!(payload[9..].starts_with(b"OpusHead"));
        let (_, payload) = read_audio_record(&mut stream).await;
        assert_eq!(&payload[9..], &[0xfc, 1, 2, 3]);
        let (_, payload) = read_audio_record(&mut stream).await;
        assert_eq!(u64::from_be_bytes(payload[..8].try_into().unwrap()), 20_000);
        // One capture at a time.
        assert_eq!(
            helper
                .start_audio(pb::AudioSource::Unspecified, 0)
                .await
                .unwrap_err(),
            HelperError::Refused("busy".into())
        );
        // Stop: the helper closes the connection; its AudioEnded is not reported.
        helper.stop_audio(&id);
        let mut rest = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
            .await
            .expect("audio connection closes")
            .unwrap();
        assert!(rest.is_empty());
        assert_eq!(phone.audio_stops.load(Ordering::SeqCst), 1);

        // A capture that the phone ends is reported.
        let (id2, _s2) = helper
            .start_audio(pb::AudioSource::Unspecified, 96_000)
            .await
            .unwrap();
        phone
            .inject_tx
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(env(Msg::AudioEnded(pb::AudioEnded {
                audio_id: id2.clone(),
                reason: "capture_error".into(),
            })))
            .unwrap();
        match next(&mut rx).await {
            HelperEvent::AudioEnded { id, reason } => {
                assert_eq!(id, id2);
                assert_eq!(reason, "capture_error");
            }
            other => panic!("unexpected {other:?}"),
        }
        // (The fake still thinks it is capturing; a real helper would not.)
        helper.stop_audio(&id2);

        // A capture that dies with the helper is reported, and a new helper serves a new one.
        let helper2 = {
            let (id3, _s3) = loop {
                match helper.start_audio(pb::AudioSource::Output, 0).await {
                    Ok(v) => break v,
                    Err(HelperError::Refused(e)) if e == "busy" => {
                        tokio::time::sleep(Duration::from_millis(20)).await
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            helper.stop();
            loop {
                if let HelperEvent::AudioEnded { id, reason } = next(&mut rx).await {
                    assert_eq!(id, id3);
                    assert_eq!(reason, "helper_exited");
                    break;
                }
            }
            let (tx, mut rx2) = mpsc::unbounded_channel();
            let h = Helper::start(
                Arc::new(FakeAdb(phone.clone())),
                "FAKE5".into(),
                fast_options(),
                tx,
            );
            wait_ready(&mut rx2).await;
            h
        };
        let (_, mut s4) = helper2
            .start_audio(pb::AudioSource::Output, 0)
            .await
            .unwrap();
        let (kind, _) = read_audio_record(&mut s4).await;
        assert_eq!(kind, 1);
    }

    /// Counts what the player hands to the audio output.
    struct Sink(Arc<Mutex<Vec<Vec<u8>>>>);
    impl crate::phone_audio::Output for Sink {
        fn push(&mut self, _pts_us: u64, packet: &[u8]) -> Result<(), String> {
            self.0.lock().unwrap().push(packet.to_vec());
            Ok(())
        }
    }

    #[tokio::test]
    async fn audio_is_played_until_stopped_and_again_after_a_helper_restart() {
        let phone = Arc::new(FakePhone::default());
        *phone.audio_packets.lock().unwrap() = (0..25u8).map(|i| vec![0xfc, i]).collect();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let helper = Arc::new(Helper::start(
            Arc::new(FakeAdb(phone.clone())),
            "FAKE6".into(),
            fast_options(),
            tx,
        ));
        wait_ready(&mut rx).await;
        for round in 0..2 {
            let (id, stream) = helper
                .start_audio(pb::AudioSource::Unspecified, 0)
                .await
                .unwrap();
            let played = Arc::new(Mutex::new(Vec::new()));
            let sink = played.clone();
            let (playing_tx, playing_rx) = oneshot::channel();
            let player = tokio::spawn(crate::phone_audio::play(
                stream,
                move |meta| {
                    assert_eq!(meta.codec, "opus");
                    Ok(Sink(sink))
                },
                move |meta| {
                    let _ = playing_tx.send(meta.source);
                },
            ));
            // The helper picked the source; the meta says which.
            assert_eq!(
                playing_rx.await.unwrap(),
                pb::AudioSource::Output as i32,
                "round {round}"
            );
            for _ in 0..200 {
                if played.lock().unwrap().len() == 25 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            // Every packet reached the output; the OpusHead config did not.
            assert_eq!(played.lock().unwrap().len(), 25);
            assert_eq!(played.lock().unwrap()[24], vec![0xfc, 24]);
            if round == 0 {
                // The helper dies: the stream ends, the supervisor says so
                // and starts a new helper that serves the next capture.
                *phone.kill_tx.lock().unwrap() = None;
                loop {
                    if let HelperEvent::AudioEnded { id: ended, reason } = next(&mut rx).await {
                        assert_eq!(ended, id);
                        assert_eq!(reason, "helper_exited");
                        break;
                    }
                }
                assert_eq!(player.await.unwrap(), Ok(()));
                wait_ready(&mut rx).await;
                assert_eq!(phone.launches.load(Ordering::SeqCst), 2);
            } else {
                // Stop from the desktop: the stream ends without an event.
                helper.stop_audio(&id);
                assert_eq!(player.await.unwrap(), Ok(()));
                assert_eq!(phone.audio_stops.load(Ordering::SeqCst), 1);
            }
        }
    }

    #[tokio::test]
    async fn frames_and_token_compare() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert_eq!(random_hex(32).len(), 64);
        assert_ne!(random_hex(32), random_hex(32));
        let mut buf = Vec::new();
        write_frame(
            &mut buf,
            &env(Msg::Connect(pb::ShellConnect {
                token: "t".into(),
                channel: pb::ShellChannel::Mirror as i32,
                ref_id: "m1".into(),
            })),
        )
        .await
        .unwrap();
        // Bytes after the frame stay unread.
        buf.extend_from_slice(b"rest");
        let mut r = buf.as_slice();
        let env = read_frame(&mut r).await.unwrap();
        assert!(matches!(env.msg, Some(Msg::Connect(c)) if c.ref_id == "m1"));
        assert_eq!(r, b"rest");
        let mut big = &[0x7f, 0xff, 0xff, 0xff][..];
        assert!(read_frame(&mut big).await.is_err());
    }
    fn two_cameras() -> Vec<pb::CameraInfo> {
        let size = |width, height| pb::CameraSize { width, height };
        vec![
            pb::CameraInfo {
                id: "0".into(),
                facing: pb::CameraFacing::Back as i32,
                sensor_orientation: 90,
                sizes: vec![size(1920, 1080), size(1280, 720), size(640, 480)],
                fps: vec![15, 30, 60],
                torch: true,
                max_zoom: 8.0,
            },
            pb::CameraInfo {
                id: "1".into(),
                facing: pb::CameraFacing::Front as i32,
                sensor_orientation: 270,
                sizes: vec![size(1920, 1080), size(960, 720)],
                fps: vec![24],
                torch: false,
                max_zoom: 1.0,
            },
        ]
    }

    #[tokio::test]
    async fn camera_list_start_configure_stop_and_helper_exit() {
        let phone = Arc::new(FakePhone::default());
        *phone.cameras.lock().unwrap() = two_cameras();
        *phone.camera_packets.lock().unwrap() = vec![
            (1, b"sps+pps".to_vec()),
            (2, b"idr".to_vec()),
            (0, b"p".to_vec()),
        ];
        let (tx, mut rx) = mpsc::unbounded_channel();
        let helper = Helper::start(
            Arc::new(FakeAdb(phone.clone())),
            "FAKE7".into(),
            fast_options(),
            tx,
        );
        assert!(matches!(
            helper.list_cameras().await,
            Err(HelperError::NotReady)
        ));
        wait_ready(&mut rx).await;
        assert!(helper.has_ability("camera"));
        assert_eq!(helper.list_cameras().await.unwrap(), two_cameras());

        let start = pb::CameraStart {
            facing: pb::CameraFacing::Front as i32,
            width: 960,
            height: 720,
            fps: 24,
            ..Default::default()
        };
        let (id, mut stream) = helper.start_camera(start.clone()).await.unwrap();
        {
            let seen = phone.camera_starts.lock().unwrap();
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].camera_id, id, "the daemon chose the id");
            assert!(!seen[0].request_id.is_empty());
            assert_eq!((seen[0].width, seen[0].height, seen[0].fps), (960, 720, 24));
        }
        // CameraMeta, the codec config, then the frames: nothing was consumed.
        let (kind, payload) = read_record(&mut stream).await;
        assert_eq!(kind, 1);
        let meta = pb::CameraMeta::decode(payload.as_slice()).unwrap();
        assert_eq!((meta.width, meta.height, meta.fps), (960, 720, 24));
        assert_eq!(meta.device_camera, "1");
        assert_eq!(meta.facing, pb::CameraFacing::Front as i32);
        let (kind, payload) = read_record(&mut stream).await;
        assert_eq!((kind, payload[8], &payload[9..]), (2, 1, &b"sps+pps"[..]));
        let (_, payload) = read_record(&mut stream).await;
        assert_eq!((payload[8], &payload[9..]), (2, &b"idr"[..]));
        let (_, payload) = read_record(&mut stream).await;
        assert_eq!(&payload[..8], &33_333u64.wrapping_mul(2).to_be_bytes());

        // One capture at a time.
        assert_eq!(
            helper.start_camera(start.clone()).await.unwrap_err(),
            HelperError::Refused("busy".into())
        );
        // Configure reaches the helper; an unknown capture does not.
        helper
            .configure_camera(pb::CameraConfigure {
                camera_id: id.clone(),
                has_torch: true,
                torch: true,
                zoom: 2.0,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            helper.configure_camera(pb::CameraConfigure {
                camera_id: "nope".into(),
                request_keyframe: true,
                ..Default::default()
            }),
            Err(HelperError::Refused("not_found".into()))
        );
        // Stop: the helper closes the connection; its CameraEnded is not reported.
        helper.stop_camera(&id);
        let mut rest = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut rest))
            .await
            .expect("camera connection closes")
            .unwrap();
        assert!(rest.is_empty());
        assert_eq!(phone.camera_stops.load(Ordering::SeqCst), 1);
        {
            let configs = phone.camera_configs.lock().unwrap();
            assert_eq!(configs.len(), 1);
            assert!(configs[0].has_torch && configs[0].torch);
            assert_eq!(configs[0].zoom, 2.0);
        }

        // A refusal carries the helper's reason.
        let disabled = pb::CameraStart {
            device_camera: "disabled".into(),
            ..Default::default()
        };
        assert_eq!(
            helper.start_camera(disabled).await.unwrap_err(),
            HelperError::Refused("camera_disabled: privacy switch".into())
        );

        // A capture that the phone ends is reported.
        let (id2, _s2) = helper.start_camera(start.clone()).await.unwrap();
        phone
            .inject_tx
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(env(Msg::CameraEnded(pb::CameraEnded {
                camera_id: id2.clone(),
                reason: "camera_disconnected".into(),
            })))
            .unwrap();
        match next(&mut rx).await {
            HelperEvent::CameraEnded { id, reason } => {
                assert_eq!(id, id2);
                assert_eq!(reason, "camera_disconnected");
            }
            other => panic!("unexpected {other:?}"),
        }

        // A capture that dies with the helper is reported as such.
        let (id3, _s3) = helper.start_camera(start).await.unwrap();
        helper.stop();
        loop {
            if let HelperEvent::CameraEnded { id, reason } = next(&mut rx).await {
                assert_eq!(id, id3);
                assert_eq!(reason, "helper_exited");
                break;
            }
        }
    }

    /// Counts what the camera reader hands to the decoder.
    type Units = Vec<(Vec<u8>, bool)>;
    struct CameraSink(Arc<Mutex<Units>>);
    impl crate::webcam::Sink for CameraSink {
        fn start(&mut self, meta: &pb::CameraMeta) -> Result<String, String> {
            assert_eq!(meta.codec, pb::VideoCodec::H264 as i32);
            Ok("fakedec".into())
        }
        fn push(&mut self, unit: Vec<u8>, key: bool) -> Result<crate::webcam::Pushed, String> {
            self.0.lock().unwrap().push((unit, key));
            Ok(crate::webcam::Pushed::Ok)
        }
    }

    #[tokio::test]
    async fn camera_is_read_until_stopped_and_again_after_a_helper_restart() {
        let phone = Arc::new(FakePhone::default());
        *phone.cameras.lock().unwrap() = two_cameras();
        let mut packets = vec![(1u8, b"cfg".to_vec()), (2, b"key".to_vec())];
        packets.extend((0..28u8).map(|i| (0, vec![b'p', i])));
        *phone.camera_packets.lock().unwrap() = packets;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let helper = Arc::new(Helper::start(
            Arc::new(FakeAdb(phone.clone())),
            "FAKE8".into(),
            fast_options(),
            tx,
        ));
        wait_ready(&mut rx).await;
        for round in 0..2 {
            // What the feature layer asks for with the back camera's list.
            let cameras = helper.list_cameras().await.unwrap();
            let back = crate::webcam::pick_camera(&cameras, "back").unwrap();
            let (width, height) = crate::webcam::choose_size(&back.sizes, 1280, 720).unwrap();
            let (id, stream) = helper
                .start_camera(pb::CameraStart {
                    facing: pb::CameraFacing::Back as i32,
                    width,
                    height,
                    fps: crate::webcam::choose_fps(&back.fps, 30),
                    ..Default::default()
                })
                .await
                .unwrap();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let (streaming_tx, mut streaming_rx) = mpsc::unbounded_channel();
            let reader = tokio::spawn(crate::webcam::run(
                stream,
                CameraSink(seen.clone()),
                move |ev| {
                    if let crate::webcam::Event::Streaming { meta, decoder } = ev {
                        let _ = streaming_tx.send((meta.clone(), decoder.to_string()));
                    }
                },
            ));
            let (meta, decoder) = streaming_rx.recv().await.unwrap();
            assert_eq!(
                (meta.width, meta.height, meta.fps),
                (1280, 720, 30),
                "round {round}"
            );
            assert_eq!(meta.device_camera, "0");
            assert_eq!(decoder, "fakedec");
            for _ in 0..200 {
                if seen.lock().unwrap().len() == 29 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            {
                // The parameter sets travel in front of the key frame.
                let seen = seen.lock().unwrap();
                assert_eq!(seen.len(), 29);
                assert_eq!(seen[0], (b"cfgkey".to_vec(), true));
                assert_eq!(seen[28], (vec![b'p', 27], false));
            }
            if round == 0 {
                // The helper dies: the stream ends, the supervisor says so
                // and starts a new helper that serves the next capture.
                *phone.kill_tx.lock().unwrap() = None;
                loop {
                    if let HelperEvent::CameraEnded { id: ended, reason } = next(&mut rx).await {
                        assert_eq!(ended, id);
                        assert_eq!(reason, "helper_exited");
                        break;
                    }
                }
                assert_eq!(reader.await.unwrap(), Ok(()));
                wait_ready(&mut rx).await;
                assert_eq!(phone.launches.load(Ordering::SeqCst), 2);
            } else {
                // Stop from the desktop: the stream ends without an event.
                helper.stop_camera(&id);
                assert_eq!(reader.await.unwrap(), Ok(()));
                assert_eq!(phone.camera_stops.load(Ordering::SeqCst), 1);
            }
        }
        assert_eq!(phone.camera_starts.lock().unwrap().len(), 2);
    }
}
