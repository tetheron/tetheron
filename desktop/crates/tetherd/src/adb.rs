// SPDX-License-Identifier: GPL-3.0-or-later
//! adb integration (ADR-0016): locating the binary, the private or shared
//! adb server, a command runner that parses output instead of trusting exit
//! codes, device tracking over `host:track-devices-l`, and the small
//! [`AdbBackend`] trait the shell-helper supervisor is written against (so
//! tests can drive it without adb).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

/// Lowest supported platform-tools version.
pub const MIN_VERSION: (u32, u32, u32) = (34, 0, 0);
/// The Android app's package (the helper lives in its dex).
pub const APP_PACKAGE: &str = "org.tether.android";
/// Port of the user's own adb server.
pub const DEFAULT_SERVER_PORT: u16 = 5037;
/// Default port of Tether's private adb server.
pub const PRIVATE_SERVER_PORT: u16 = 5038;

/// Timeout of quick adb commands (`devices`, `reverse`, `start-server`).
pub const QUICK: Duration = Duration::from_secs(10);

/// Why an adb call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdbError {
    /// The process could not be started.
    Spawn(String),
    /// No answer within the time limit (the process was killed).
    Timeout,
    /// adb answered with an error (its text).
    Failed(String),
}

impl std::fmt::Display for AdbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AdbError::Spawn(e) => write!(f, "cannot run adb: {e}"),
            AdbError::Timeout => write!(f, "adb did not answer in time"),
            AdbError::Failed(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for AdbError {}

// ----- binary and version ---------------------------------------------------------

/// Locate adb: the configured path, then `PATH`, then the usual SDK places.
pub fn find_binary(configured: &str) -> Option<PathBuf> {
    let configured = configured.trim();
    if !configured.is_empty() {
        let p = PathBuf::from(configured);
        return is_executable(&p).then_some(p);
    }
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join("adb")).collect())
        .unwrap_or_default();
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(root) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            candidates.push(PathBuf::from(root).join("platform-tools").join("adb"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join("Android/Sdk/platform-tools/adb"));
    }
    candidates.into_iter().find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Platform-tools version from `adb version` output (the `Version x.y.z`
/// line; the first line is the protocol version and is ignored).
pub fn parse_version(output: &str) -> Option<(u32, u32, u32)> {
    for line in output.lines() {
        let Some(rest) = line.trim().strip_prefix("Version ") else {
            continue;
        };
        let mut nums = rest
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .map(|s| s.parse::<u32>().ok());
        let major = nums.next()??;
        let minor = nums.next().flatten().unwrap_or(0);
        let patch = nums.next().flatten().unwrap_or(0);
        // "Version 35" alone would be odd, but "34.0" is accepted.
        return Some((major, minor, patch));
    }
    None
}

/// `x.y.z`.
pub fn version_string(v: (u32, u32, u32)) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

/// Run `adb version` on `binary`.
pub async fn probe_version(binary: &Path) -> Option<(u32, u32, u32)> {
    let mut cmd = Command::new(binary);
    cmd.arg("version");
    let out = run_command(cmd, QUICK).await.ok()?;
    parse_version(&out.text())
}

// ----- device list ----------------------------------------------------------------

/// How an adb device is attached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Transport {
    /// Cable (or an emulator).
    Usb,
    /// Wireless debugging / TCP.
    Wifi,
}

impl Transport {
    /// D-Bus string.
    pub fn as_str(self) -> &'static str {
        match self {
            Transport::Usb => "usb",
            Transport::Wifi => "wifi",
        }
    }
}

/// One line of `adb devices -l` / one entry of a `track-devices-l` list.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct DeviceEntry {
    /// Serial as adb names the transport (`R58N30ABCDE`, `192.168.1.7:41235`,
    /// `adb-R58N30ABCDE-AbCdEf._adb-tls-connect._tcp`).
    pub serial: String,
    /// `device`, `unauthorized`, `offline`, `authorizing`, `connecting`,
    /// `no permissions`, `recovery`, ...
    pub state: String,
    /// `model:` field (underscores as printed).
    pub model: String,
    /// `product:` field.
    pub product: String,
    /// `transport_id:` field.
    pub transport_id: String,
}

impl DeviceEntry {
    /// Usable for commands.
    pub fn authorised(&self) -> bool {
        self.state == "device"
    }

    /// Cable or network, judged from the serial.
    pub fn transport(&self) -> Transport {
        transport_of(&self.serial)
    }
}

/// Cable or network, judged from an adb serial.
pub fn transport_of(serial: &str) -> Transport {
    if serial.contains("._adb-tls-connect._tcp") || serial.parse::<std::net::SocketAddr>().is_ok() {
        return Transport::Wifi;
    }
    // host:port with a name instead of an address.
    match serial.rsplit_once(':') {
        Some((host, port))
            if !host.is_empty() && port.parse::<u16>().is_ok() && !host.starts_with("emulator") =>
        {
            Transport::Wifi
        }
        _ => Transport::Usb,
    }
}

/// The hardware serial (`ro.serialno`) inside a Wireless debugging instance
/// name or mDNS-style adb serial: `adb-<serial>-<suffix>[._adb-tls-connect._tcp]`.
pub fn hw_serial_from_instance(name: &str) -> Option<String> {
    let name = name.split("._adb-tls-").next().unwrap_or(name);
    let rest = name.strip_prefix("adb-")?;
    let (serial, suffix) = rest.rsplit_once('-')?;
    (!serial.is_empty() && !suffix.is_empty()).then(|| serial.to_string())
}

/// Parse `adb devices -l` output or a `host:track-devices-l` payload.
pub fn parse_devices(text: &str) -> Vec<DeviceEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with('*')
            || line.starts_with("List of devices")
            || line.starts_with("adb:")
            || line.starts_with("error:")
        {
            continue;
        }
        let Some((serial, rest)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let rest = rest.trim_start();
        let mut entry = DeviceEntry {
            serial: serial.to_string(),
            ..Default::default()
        };
        let fields = if let Some(after) = rest.strip_prefix("no permissions") {
            entry.state = "no permissions".into();
            // "(user in plugdev group; are your udev rules wrong?); see [url]" follows.
            after
        } else {
            let (state, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            entry.state = state.to_string();
            after
        };
        if entry.state.is_empty() {
            continue;
        }
        for tok in fields.split_whitespace() {
            match tok.split_once(':') {
                Some(("model", v)) => entry.model = v.to_string(),
                Some(("product", v)) => entry.product = v.to_string(),
                Some(("transport_id", v)) => entry.transport_id = v.to_string(),
                _ => {}
            }
        }
        out.push(entry);
    }
    out
}

// ----- pair / connect output --------------------------------------------------------

/// Result of `adb pair`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairOutcome {
    /// `Successfully paired to <addr> [guid=<guid>]`.
    Paired {
        /// Instance name of the phone's connect service (`adb-<serial>-<suffix>`).
        guid: String,
    },
    /// Anything else, with adb's text.
    Failed(String),
}

/// Parse the output of `adb pair` (stdout and stderr together).
pub fn parse_pair(text: &str) -> PairOutcome {
    for line in text.lines() {
        let line = line.trim();
        // With a prompted code the success text follows the prompt on one line.
        if line.contains("Successfully paired to") {
            let guid = line
                .split_once("[guid=")
                .and_then(|(_, g)| g.split_once(']'))
                .map(|(g, _)| g.trim().to_string())
                .unwrap_or_default();
            return PairOutcome::Paired { guid };
        }
    }
    PairOutcome::Failed(first_error_line(text, "adb pair printed nothing"))
}

/// Result of `adb connect`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectOutcome {
    /// `connected to <addr>`.
    Connected,
    /// `already connected to <addr>`.
    AlreadyConnected,
    /// `failed to connect to ...`, `failed to authenticate to ...`, or anything else.
    Failed(String),
}

/// Parse the output of `adb connect` (it exits with 0 on failure).
pub fn parse_connect(text: &str) -> ConnectOutcome {
    for line in text.lines() {
        let line = line.trim();
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("failed to") || lower.starts_with("error") {
            return ConnectOutcome::Failed(line.to_string());
        }
        if lower.starts_with("already connected to") {
            return ConnectOutcome::AlreadyConnected;
        }
        if lower.starts_with("connected to") {
            return ConnectOutcome::Connected;
        }
    }
    ConnectOutcome::Failed(first_error_line(text, "adb connect printed nothing"))
}

/// Whether `adb connect` failed because the phone no longer accepts our key.
pub fn is_auth_failure(detail: &str) -> bool {
    detail
        .to_ascii_lowercase()
        .contains("failed to authenticate")
}

/// First non-empty line that is not a server start notice.
fn first_error_line(text: &str, fallback: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('*'))
        .unwrap_or(fallback)
        .to_string()
}

/// APK path from `pm path <package>` (`package:<path>`; the base APK when
/// the app is split).
pub fn parse_pm_path(text: &str) -> Option<String> {
    let paths: Vec<&str> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("package:"))
        .map(str::trim)
        .filter(|p| p.starts_with('/'))
        .collect();
    paths
        .iter()
        .find(|p| p.ends_with("/base.apk"))
        .or(paths.first())
        .map(|p| p.to_string())
}

/// An error adb printed for a command that prints nothing (or little) on
/// success, e.g. `reverse`: `adb: error: ...`, `error: ...`, `adb: device
/// '...' not found`.
pub fn command_error(text: &str) -> Option<String> {
    text.lines().map(str::trim).find_map(|l| {
        let lower = l.to_ascii_lowercase();
        (lower.starts_with("adb: ") || lower.starts_with("error:") || lower.contains("error: "))
            .then(|| l.to_string())
    })
}

// ----- host:track-devices-l -----------------------------------------------------------

/// Read one `<4 hex length><payload>` block of the adb host protocol.
pub async fn read_host_block<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<String> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = std::str::from_utf8(&len)
        .ok()
        .and_then(|s| usize::from_str_radix(s, 16).ok())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad length"))?;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// The request for a host service: `<4 hex length><service>`.
pub fn host_request(service: &str) -> String {
    format!("{:04x}{service}", service.len())
}

/// Follow the device list of the adb server on `127.0.0.1:port`. Calls
/// `on_list` with every list the server sends; returns when the connection
/// ends (`Ok`) or could not be set up (`Err`).
pub async fn track_devices<F>(port: u16, mut on_list: F) -> std::io::Result<()>
where
    F: FnMut(Vec<DeviceEntry>),
{
    let mut s = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "connect timed out"))??;
    s.write_all(host_request("host:track-devices-l").as_bytes())
        .await?;
    let mut status = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut status))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "no status"))??;
    if &status != b"OKAY" {
        let detail = read_host_block(&mut s).await.unwrap_or_default();
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!("track-devices-l refused: {detail}"),
        ));
    }
    loop {
        match read_host_block(&mut s).await {
            Ok(block) => on_list(parse_devices(&block)),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

// ----- running adb ------------------------------------------------------------------

/// Captured output of a finished adb process.
#[derive(Debug, Clone, Default)]
pub struct Output {
    /// Standard output.
    pub stdout: String,
    /// Standard error.
    pub stderr: String,
    /// Exit code (informational only; adb's are unreliable).
    pub code: Option<i32>,
}

impl Output {
    /// stdout followed by stderr.
    pub fn text(&self) -> String {
        if self.stderr.trim().is_empty() {
            self.stdout.clone()
        } else {
            format!("{}\n{}", self.stdout, self.stderr)
        }
    }
}

async fn run_command(mut cmd: Command, timeout: Duration) -> Result<Output, AdbError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| AdbError::Spawn(e.to_string()))?;
    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Err(_) => Err(AdbError::Timeout),
        Ok(Err(e)) => Err(AdbError::Spawn(e.to_string())),
        Ok(Ok(out)) => Ok(Output {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            code: out.status.code(),
        }),
    }
}

/// Whether an adb server accepts connections on `port`.
async fn server_listening(port: u16) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(1),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await,
        Ok(Ok(_))
    )
}

/// Which adb server a command talks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerKind {
    /// Tether's own server: own key directory and port, no USB, no mDNS.
    Private,
    /// The user's default server and key.
    Shared,
}

/// Binary plus the environment that selects a server (ADR-0016).
#[derive(Clone, Debug)]
pub struct AdbEnv {
    /// The adb binary.
    pub binary: PathBuf,
    /// Private or shared.
    pub kind: ServerKind,
    /// `HOME` for adb in private mode (the key lives in `<home>/.android`).
    pub home: PathBuf,
    /// Server port.
    pub port: u16,
}

impl AdbEnv {
    /// Tether's private server with its key under `home`.
    pub fn private(binary: &Path, home: &Path, port: u16) -> Self {
        Self {
            binary: binary.to_path_buf(),
            kind: ServerKind::Private,
            home: home.to_path_buf(),
            port,
        }
    }

    /// The user's own server (port from `ANDROID_ADB_SERVER_PORT`, else 5037).
    pub fn shared(binary: &Path) -> Self {
        let port = std::env::var("ANDROID_ADB_SERVER_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(DEFAULT_SERVER_PORT);
        Self {
            binary: binary.to_path_buf(),
            kind: ServerKind::Shared,
            home: PathBuf::new(),
            port,
        }
    }

    /// Environment overrides of this server.
    pub fn envs(&self) -> Vec<(&'static str, String)> {
        match self.kind {
            ServerKind::Shared => Vec::new(),
            ServerKind::Private => vec![
                ("HOME", self.home.to_string_lossy().into_owned()),
                (
                    "ANDROID_USER_HOME",
                    self.home.join(".android").to_string_lossy().into_owned(),
                ),
                ("ANDROID_ADB_SERVER_PORT", self.port.to_string()),
                ("ADB_MDNS", "0".into()),
                ("ADB_MDNS_AUTO_CONNECT", "0".into()),
                ("ADB_USB", "0".into()),
            ],
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.binary);
        if self.kind == ServerKind::Private {
            // Variables that would point adb at another server or key.
            for var in ["ADB_SERVER_SOCKET", "ADB_VENDOR_KEYS", "ANDROID_SERIAL"] {
                cmd.env_remove(var);
            }
        } else {
            cmd.env_remove("ANDROID_SERIAL");
        }
        for (k, v) in self.envs() {
            cmd.env(k, v);
        }
        cmd
    }
}

/// A long-running `adb shell` child (the helper's lifetime).
pub struct ShellProcess {
    /// The remote command's stdin; dropping it closes it.
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    /// Lines the command printed (stdout and stderr).
    pub lines: mpsc::UnboundedReceiver<String>,
    /// Fires when the process ended, with a short description.
    pub exit: oneshot::Receiver<String>,
    /// Cancel to kill the process.
    pub kill: CancellationToken,
}

/// The adb operations the helper supervisor needs.
#[async_trait]
pub trait AdbBackend: Send + Sync + 'static {
    /// `adb -s <serial> shell <command>`; the command's output.
    async fn shell(
        &self,
        serial: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<String, AdbError>;
    /// `adb -s <serial> reverse <remote> <local>`.
    async fn reverse(&self, serial: &str, remote: &str, local: &str) -> Result<(), AdbError>;
    /// `adb -s <serial> reverse --remove <remote>` (best effort).
    async fn reverse_remove(&self, serial: &str, remote: &str);
    /// `adb -s <serial> shell <command>` with piped stdin, left running.
    async fn spawn_shell(&self, serial: &str, command: &str) -> Result<ShellProcess, AdbError>;
}

/// The real adb binary against one server.
#[derive(Clone, Debug)]
pub struct RealAdb {
    /// Binary and environment.
    pub env: AdbEnv,
    /// Held while the server is checked and started; see
    /// [`RealAdb::ensure_server`].
    start_gate: Arc<tokio::sync::Mutex<()>>,
}

impl RealAdb {
    /// Wrap an environment.
    pub fn new(env: AdbEnv) -> Self {
        Self {
            env,
            start_gate: Arc::default(),
        }
    }

    /// Start the server if it is not listening, one caller at a time.
    ///
    /// Every adb command starts a server when it finds none. Two commands
    /// that do so at the same moment each fork one: the second server cannot
    /// bind the port and aborts ("could not install *smartsocket* listener:
    /// Address already in use", a core dump in the journal), and its command
    /// fails with "cannot connect to daemon". At daemon start `start-server`
    /// and the `connect` to a phone found over mDNS used to meet like this.
    async fn ensure_server(&self) {
        let _gate = self.start_gate.lock().await;
        if server_listening(self.env.port).await {
            return;
        }
        if let Err(e) = self.start_server_gated().await {
            debug!("adb[{:?}] start-server: {e}", self.env.kind);
        }
    }

    /// Run adb with `args`, with the server started first.
    pub async fn run(&self, args: &[&str], timeout: Duration) -> Result<Output, AdbError> {
        self.ensure_server().await;
        self.run_unguarded(args, timeout).await
    }

    /// Run adb with `args` as they are (for `start-server` and `kill-server`).
    async fn run_unguarded(&self, args: &[&str], timeout: Duration) -> Result<Output, AdbError> {
        let mut cmd = self.env.command();
        cmd.args(args);
        let out = run_command(cmd, timeout).await;
        match &out {
            Ok(o) => debug!(
                "adb[{:?}] {} -> code {:?}: {}",
                self.env.kind,
                redact(args),
                o.code,
                o.text().trim().chars().take(300).collect::<String>()
            ),
            Err(e) => debug!("adb[{:?}] {} -> {e}", self.env.kind, redact(args)),
        }
        out
    }

    /// `adb start-server` (creates the key on first use in private mode).
    pub async fn start_server(&self) -> Result<(), AdbError> {
        let _gate = self.start_gate.lock().await;
        self.start_server_gated().await
    }

    /// `start_server` for a caller that holds the gate.
    async fn start_server_gated(&self) -> Result<(), AdbError> {
        if self.env.kind == ServerKind::Private {
            if let Err(e) = std::fs::create_dir_all(&self.env.home) {
                return Err(AdbError::Spawn(format!(
                    "cannot create {}: {e}",
                    self.env.home.display()
                )));
            }
            use std::os::unix::fs::PermissionsExt;
            let _ =
                std::fs::set_permissions(&self.env.home, std::fs::Permissions::from_mode(0o700));
        }
        let out = self
            .run_unguarded(&["start-server"], Duration::from_secs(20))
            .await?;
        let text = out.text();
        if text.contains("cannot bind")
            || text.contains("failed to start daemon")
            || text.contains("cannot connect to daemon")
        {
            return Err(AdbError::Failed(first_error_line(
                &text,
                "start-server failed",
            )));
        }
        Ok(())
    }

    /// `adb kill-server` (private server only; never the user's).
    pub async fn kill_server(&self) {
        if self.env.kind == ServerKind::Private {
            let _gate = self.start_gate.lock().await;
            let _ = self.run_unguarded(&["kill-server"], QUICK).await;
        }
    }

    /// `adb devices -l`.
    pub async fn devices(&self) -> Result<Vec<DeviceEntry>, AdbError> {
        let out = self.run(&["devices", "-l"], QUICK).await?;
        if !out.stdout.contains("List of devices") {
            return Err(AdbError::Failed(first_error_line(
                &out.text(),
                "adb devices printed nothing",
            )));
        }
        Ok(parse_devices(&out.stdout))
    }

    /// `adb pair <addr> <secret>`.
    pub async fn pair(&self, addr: &str, secret: &str) -> Result<PairOutcome, AdbError> {
        let out = self
            .run(&["pair", addr, secret], Duration::from_secs(30))
            .await?;
        Ok(parse_pair(&out.text()))
    }

    /// `adb connect <addr>`.
    pub async fn connect(&self, addr: &str) -> Result<ConnectOutcome, AdbError> {
        let out = self
            .run(&["connect", addr], Duration::from_secs(15))
            .await?;
        Ok(parse_connect(&out.text()))
    }

    /// `adb disconnect <addr>` (best effort).
    pub async fn disconnect(&self, addr: &str) {
        let _ = self.run(&["disconnect", addr], QUICK).await;
    }
}

/// Command line for the log, without pairing secrets or link tokens.
fn redact(args: &[&str]) -> String {
    let mut out: Vec<String> = Vec::with_capacity(args.len());
    for (i, a) in args.iter().enumerate() {
        if args.first() == Some(&"pair") && i == 2 {
            out.push("<secret>".into());
        } else if let Some((head, _)) = a.split_once("--es token ") {
            out.push(format!("{head}--es token <token>"));
        } else {
            out.push((*a).to_string());
        }
    }
    out.join(" ")
}

#[async_trait]
impl AdbBackend for RealAdb {
    async fn shell(
        &self,
        serial: &str,
        command: &str,
        timeout: Duration,
    ) -> Result<String, AdbError> {
        let out = self.run(&["-s", serial, "shell", command], timeout).await?;
        // adb's own failures ("adb: device '...' not found", "error: closed")
        // arrive on stderr with nothing on stdout.
        if out.stdout.trim().is_empty() {
            if let Some(e) = command_error(&out.stderr) {
                return Err(AdbError::Failed(e));
            }
        }
        Ok(out.text())
    }

    async fn reverse(&self, serial: &str, remote: &str, local: &str) -> Result<(), AdbError> {
        let out = self
            .run(&["-s", serial, "reverse", remote, local], QUICK)
            .await?;
        match command_error(&out.text()) {
            Some(e) => Err(AdbError::Failed(e)),
            None => Ok(()),
        }
    }

    async fn reverse_remove(&self, serial: &str, remote: &str) {
        let _ = self
            .run(&["-s", serial, "reverse", "--remove", remote], QUICK)
            .await;
    }

    async fn spawn_shell(&self, serial: &str, command: &str) -> Result<ShellProcess, AdbError> {
        self.ensure_server().await;
        let mut cmd = self.env.command();
        cmd.args(["-s", serial, "shell", command])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| AdbError::Spawn(e.to_string()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AdbError::Spawn("no stdin pipe".into()))?;
        let (tx, lines) = mpsc::unbounded_channel();
        if let Some(out) = child.stdout.take() {
            tokio::spawn(forward_lines(out, tx.clone()));
        }
        if let Some(err) = child.stderr.take() {
            tokio::spawn(forward_lines(err, tx));
        }
        let (exit_tx, exit) = oneshot::channel();
        let kill = CancellationToken::new();
        let killed = kill.clone();
        tokio::spawn(async move {
            let status = tokio::select! {
                s = child.wait() => s,
                _ = killed.cancelled() => {
                    if let Err(e) = child.kill().await {
                        warn!("cannot kill adb shell: {e}");
                    }
                    child.wait().await
                }
            };
            let text = match status {
                Ok(s) => match s.code() {
                    Some(c) => format!("exit code {c}"),
                    None => "killed".to_string(),
                },
                Err(e) => format!("wait failed: {e}"),
            };
            let _ = exit_tx.send(text);
        });
        Ok(ShellProcess {
            stdin: Box::new(stdin),
            lines,
            exit,
            kill,
        })
    }
}

async fn forward_lines<R: AsyncRead + Unpin>(r: R, tx: mpsc::UnboundedSender<String>) {
    let mut lines = BufReader::new(r).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if tx.send(line).is_err() {
            break;
        }
    }
}

/// Quote `s` for the remote `sh` (single quotes).
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Captured on this project's test machine (Google platform-tools
    // 35.0.0-11411520, Galaxy A55 over USB) unless marked otherwise.
    const VERSION_GOOGLE_35: &str = "Android Debug Bridge version 1.0.41\n\
Version 35.0.0-11411520\n\
Installed as /usr/lib/android-sdk/platform-tools/adb\n\
Running on Linux 6.17.0-1032-oem (x86_64)\n";

    #[test]
    fn version_lines() {
        assert_eq!(parse_version(VERSION_GOOGLE_35), Some((35, 0, 0)));
        // Ubuntu 24.04 / Debian 13 packages.
        assert_eq!(
            parse_version(
                "Android Debug Bridge version 1.0.41\nVersion 34.0.4-debian\nInstalled as /usr/lib/android-sdk/platform-tools/adb\n"
            ),
            Some((34, 0, 4))
        );
        assert_eq!(
            parse_version("Android Debug Bridge version 1.0.41\nVersion 29.0.6-debian\n"),
            Some((29, 0, 6))
        );
        assert_eq!(
            parse_version("Android Debug Bridge version 1.0.41\r\nVersion 37.0.1-14910828\r\n"),
            Some((37, 0, 1))
        );
        // The protocol version on the first line is not the tools version.
        assert_eq!(parse_version("Android Debug Bridge version 1.0.41\n"), None);
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("Version banana"), None);
        assert!((29, 0, 6) < MIN_VERSION);
        assert!((34, 0, 0) >= MIN_VERSION);
        assert!((35, 0, 0) >= MIN_VERSION);
        assert_eq!(version_string((34, 0, 4)), "34.0.4");
    }

    #[test]
    fn devices_usb_real_capture() {
        let text = "List of devices attached\n\
R58N30ABCDE            device 6-1 product:a55xnsins model:SM_A556E device:a55x transport_id:1\n\
\n";
        let d = parse_devices(text);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].serial, "R58N30ABCDE");
        assert_eq!(d[0].state, "device");
        assert!(d[0].authorised());
        assert_eq!(d[0].model, "SM_A556E");
        assert_eq!(d[0].product, "a55xnsins");
        assert_eq!(d[0].transport_id, "1");
        assert_eq!(d[0].transport(), Transport::Usb);
    }

    #[test]
    fn devices_mixed_states() {
        let text = "* daemon not running; starting now at tcp:5037\n\
* daemon started successfully\n\
List of devices attached\n\
R58N30ABCDE            unauthorized usb:1-2 transport_id:3\n\
192.168.1.23:41235     device product:a55xnsins model:SM_A556E device:a55x transport_id:4\n\
adb-R58N30ABCDE-TnSdi9._adb-tls-connect._tcp device product:a55xnsins model:SM_A556E device:a55x transport_id:7\n\
0123456789ABCDEF       no permissions (user in plugdev group; are your udev rules wrong?); see [http://developer.android.com/tools/device.html] usb:1-4 transport_id:5\n\
192.168.1.40:5555      offline transport_id:6\n\
emulator-5554          device product:sdk_gphone64_x86_64 model:sdk_gphone64_x86_64 device:emu64xa transport_id:8\n\
R58M12345              authorizing usb:1-3 transport_id:9\n";
        let d = parse_devices(text);
        let states: Vec<(&str, &str)> = d
            .iter()
            .map(|e| (e.serial.as_str(), e.state.as_str()))
            .collect();
        assert_eq!(
            states,
            vec![
                ("R58N30ABCDE", "unauthorized"),
                ("192.168.1.23:41235", "device"),
                ("adb-R58N30ABCDE-TnSdi9._adb-tls-connect._tcp", "device"),
                ("0123456789ABCDEF", "no permissions"),
                ("192.168.1.40:5555", "offline"),
                ("emulator-5554", "device"),
                ("R58M12345", "authorizing"),
            ]
        );
        assert_eq!(d[0].transport(), Transport::Usb);
        assert!(!d[0].authorised());
        assert_eq!(d[1].transport(), Transport::Wifi);
        assert_eq!(d[1].model, "SM_A556E");
        assert_eq!(d[2].transport(), Transport::Wifi);
        assert_eq!(d[3].transport(), Transport::Usb);
        assert_eq!(d[3].transport_id, "5");
        assert_eq!(d[5].transport(), Transport::Usb);
        assert!(parse_devices("List of devices attached\n\n").is_empty());
        assert!(parse_devices("").is_empty());
        assert!(
            parse_devices("adb: failed to check server version: cannot connect to daemon\n")
                .is_empty()
        );
    }

    #[test]
    fn instance_names() {
        assert_eq!(
            hw_serial_from_instance("adb-R58N30ABCDE-TnSdi9").as_deref(),
            Some("R58N30ABCDE")
        );
        assert_eq!(
            hw_serial_from_instance("adb-R58N30ABCDE-TnSdi9._adb-tls-connect._tcp").as_deref(),
            Some("R58N30ABCDE")
        );
        // A serial that itself contains a dash keeps it.
        assert_eq!(
            hw_serial_from_instance("adb-AB-12-xyz").as_deref(),
            Some("AB-12")
        );
        assert_eq!(hw_serial_from_instance("studio-abcdefghij"), None);
        assert_eq!(hw_serial_from_instance("adb-noSuffix"), None);
        assert_eq!(transport_of("[fe80::1]:5555"), Transport::Wifi);
        assert_eq!(transport_of("phone.local:5555"), Transport::Wifi);
    }

    #[test]
    fn pair_output() {
        // Strings from client/adb_wifi.cpp (platform-tools 35.0.2).
        assert_eq!(
            parse_pair("Successfully paired to 192.168.1.23:37215 [guid=adb-R58N30ABCDE-TnSdi9]\n"),
            PairOutcome::Paired {
                guid: "adb-R58N30ABCDE-TnSdi9".into()
            }
        );
        assert_eq!(
            parse_pair(
                "Enter pairing code: Successfully paired to 192.168.1.23:37215 [guid=adb-X-y]\n"
            ),
            PairOutcome::Paired {
                guid: "adb-X-y".into()
            }
        );
        assert_eq!(
            parse_pair("Failed: Wrong password or connection was dropped.\n"),
            PairOutcome::Failed("Failed: Wrong password or connection was dropped.".into())
        );
        // Real capture: nothing listens on the port (35.0.0, exit code 1).
        assert_eq!(
            parse_pair("error: protocol fault (couldn't read status message): Success\n"),
            PairOutcome::Failed(
                "error: protocol fault (couldn't read status message): Success".into()
            )
        );
        assert_eq!(
            parse_pair("Failed: Unable to start pairing client.\n"),
            PairOutcome::Failed("Failed: Unable to start pairing client.".into())
        );
        assert_eq!(
            parse_pair(""),
            PairOutcome::Failed("adb pair printed nothing".into())
        );
        // A success without a guid still counts (older builds).
        assert_eq!(
            parse_pair("* daemon started successfully\nSuccessfully paired to 10.0.0.2:4444\n"),
            PairOutcome::Paired {
                guid: String::new()
            }
        );
    }

    #[test]
    fn connect_output() {
        assert_eq!(
            parse_connect("connected to 192.168.1.23:41235\n"),
            ConnectOutcome::Connected
        );
        assert_eq!(
            parse_connect("already connected to 192.168.1.23:41235\n"),
            ConnectOutcome::AlreadyConnected
        );
        // Real captures (35.0.0; both with exit code 0).
        assert_eq!(
            parse_connect("failed to connect to '127.0.0.1:9': Connection refused\n"),
            ConnectOutcome::Failed("failed to connect to '127.0.0.1:9': Connection refused".into())
        );
        assert_eq!(
            parse_connect("failed to connect to '192.0.2.1:5555': Connection timed out\n"),
            ConnectOutcome::Failed(
                "failed to connect to '192.0.2.1:5555': Connection timed out".into()
            )
        );
        let auth = parse_connect("failed to authenticate to 192.168.1.23:41235\n");
        assert!(matches!(&auth, ConnectOutcome::Failed(d) if is_auth_failure(d)));
        assert!(!is_auth_failure(
            "failed to connect to '127.0.0.1:9': Connection refused"
        ));
        assert_eq!(
            parse_connect("* daemon not running; starting now at tcp:5038\n* daemon started successfully\nconnected to 10.0.0.2:5555\n"),
            ConnectOutcome::Connected
        );
        assert_eq!(
            parse_connect(""),
            ConnectOutcome::Failed("adb connect printed nothing".into())
        );
    }

    #[test]
    fn pm_path_and_command_errors() {
        // Real capture.
        assert_eq!(
            parse_pm_path(
                "package:/data/app/~~dxdi4IHhdSTRJNZJlopYJA==/org.tether.android-XSEq45444_fG9uWJME4eZQ==/base.apk\n"
            )
            .as_deref(),
            Some("/data/app/~~dxdi4IHhdSTRJNZJlopYJA==/org.tether.android-XSEq45444_fG9uWJME4eZQ==/base.apk")
        );
        assert_eq!(
            parse_pm_path(
                "package:/data/app/x/split_config.arm64_v8a.apk\npackage:/data/app/x/base.apk\n"
            )
            .as_deref(),
            Some("/data/app/x/base.apk")
        );
        assert_eq!(parse_pm_path(""), None);
        assert_eq!(parse_pm_path("adb: device 'nosuch' not found\n"), None);
        // Real captures.
        assert_eq!(
            command_error("adb: error: device 'nosuch' not found\n").as_deref(),
            Some("adb: error: device 'nosuch' not found")
        );
        assert_eq!(
            command_error("adb: device 'nosuch' not found\n").as_deref(),
            Some("adb: device 'nosuch' not found")
        );
        assert_eq!(command_error(""), None);
        assert_eq!(command_error("38531\n"), None);
        assert_eq!(sh_quote("/a b/c'd"), "'/a b/c'\\''d'");
    }

    #[tokio::test]
    async fn track_devices_blocks() {
        assert_eq!(
            host_request("host:track-devices-l"),
            "0014host:track-devices-l"
        );
        // Real capture of the first list (after the OKAY status).
        let wire = b"005eR58N30ABCDE            device 6-1 product:a55xnsins model:SM_A556E device:a55x transport_id:1\n0000";
        let mut r = &wire[..];
        let first = read_host_block(&mut r).await.unwrap();
        let d = parse_devices(&first);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].serial, "R58N30ABCDE");
        assert_eq!(d[0].state, "device");
        let second = read_host_block(&mut r).await.unwrap();
        assert!(parse_devices(&second).is_empty());
        assert!(read_host_block(&mut r).await.is_err());
        let mut bad = &b"zzzz"[..];
        assert!(read_host_block(&mut bad).await.is_err());
    }

    /// A stand-in for adb that logs when each call begins and ends. Its
    /// `start-server` creates the file `started` and returns once the file
    /// `listening` is there, as the real one returns once the server answers.
    fn logging_adb(dir: &Path) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let log = dir.join("calls.log");
        let bin = dir.join("adb");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho \"begin $1\" >>{dir}/calls.log\n\
                 if [ \"$1\" = start-server ]; then\n\
                 sleep 0.2\n: >{dir}/started\n\
                 while [ ! -e {dir}/listening ]; do sleep 0.02; done\nfi\n\
                 echo \"end $1\" >>{dir}/calls.log\n",
                dir = dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A test on another thread that forks while the script is written
        // keeps it open for a moment: "Text file busy". Wait that out.
        for _ in 0..50 {
            match std::process::Command::new(&bin).arg("probe").status() {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => break,
            }
        }
        let _ = std::fs::remove_file(&log);
        (bin, log)
    }

    #[tokio::test]
    async fn commands_do_not_race_to_start_the_server() {
        // Bound but not listening: the server is down, and no other test
        // can get the port.
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let port = socket.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let (bin, log) = logging_adb(dir.path());
        // The "server": listens once the stand-in's start-server asks.
        let (started, listening) = (dir.path().join("started"), dir.path().join("listening"));
        let server = tokio::spawn(async move {
            while !started.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let listener = socket.listen(8).unwrap();
            std::fs::write(listening, "").unwrap();
            listener
        });
        let adb = RealAdb::new(AdbEnv::private(&bin, &dir.path().join("home"), port));
        // What the daemon does at its start, all at once.
        let (a, b, c) = tokio::join!(
            adb.start_server(),
            adb.run(&["connect", "10.0.0.2:5555"], QUICK),
            adb.run(&["devices", "-l"], QUICK),
        );
        a.unwrap();
        b.unwrap();
        c.unwrap();
        let _listener = server.await.unwrap();
        let calls = std::fs::read_to_string(&log).unwrap();
        let calls: Vec<&str> = calls.lines().collect();
        // One server start, finished before any other adb process begins.
        assert_eq!(
            calls[..2],
            ["begin start-server", "end start-server"],
            "{calls:?}"
        );
        let starts = calls.iter().filter(|c| **c == "begin start-server").count();
        assert_eq!(starts, 1, "{calls:?}");
        assert!(calls.contains(&"end connect") && calls.contains(&"end devices"));
    }

    #[tokio::test]
    async fn a_running_server_is_not_started_again() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let (bin, log) = logging_adb(dir.path());
        let adb = RealAdb::new(AdbEnv::private(&bin, &dir.path().join("home"), port));
        adb.run(&["devices", "-l"], QUICK).await.unwrap();
        let calls = std::fs::read_to_string(&log).unwrap();
        assert_eq!(calls, "begin devices\nend devices\n");
    }

    #[test]
    fn private_environment() {
        let env = AdbEnv::private(
            Path::new("/usr/bin/adb"),
            Path::new("/data/tether/adb"),
            5038,
        );
        let envs = env.envs();
        let get = |k: &str| {
            envs.iter()
                .find(|(key, _)| *key == k)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("HOME"), Some("/data/tether/adb"));
        assert_eq!(get("ANDROID_USER_HOME"), Some("/data/tether/adb/.android"));
        assert_eq!(get("ANDROID_ADB_SERVER_PORT"), Some("5038"));
        assert_eq!(get("ADB_MDNS"), Some("0"));
        assert_eq!(get("ADB_USB"), Some("0"));
        assert!(AdbEnv::shared(Path::new("/usr/bin/adb")).envs().is_empty());
        assert_eq!(
            redact(&["pair", "10.0.0.2:4444", "hunter2"]),
            "pair 10.0.0.2:4444 <secret>"
        );
        assert_eq!(
            redact(&["-s", "X", "shell", "am broadcast -n a/.b --es token abcdef"]),
            "-s X shell am broadcast -n a/.b --es token <token>"
        );
    }
}
