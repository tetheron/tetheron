// SPDX-License-Identifier: GPL-3.0-or-later
//! "Send to <phone> using Tetheron" in the file manager's right-click menu
//! (`file_manager_entries` in `config.toml`, `FileManagerEntries` on D-Bus).
//!
//! The daemon keeps one entry for each paired phone, for the user only:
//!
//! - Nemo: `$XDG_DATA_HOME/nemo/actions/tetheron-send-<id16>.nemo_action`
//! - Files (Nautilus): a script in `$XDG_DATA_HOME/nautilus/scripts/` whose
//!   file name is the text of the entry (it shows under "Scripts")
//! - Dolphin: `$XDG_DATA_HOME/kio/servicemenus/tetheron-send-<id16>.desktop`
//!
//! Thunar keeps its custom actions in one file that Thunar itself rewrites
//! (`~/.config/Thunar/uca.xml`); that one is left to the user, see
//! docs/how-to/transfer-files-and-photos.md.
//!
//! Every entry runs `tether-cli send-file --notify <device id> <files>`.
//!
//! Rules this module keeps:
//!
//! - A file is written only for a file manager that is installed or that
//!   has its directory in the user's data directory already.
//! - Every file carries [`MARKER`]. Only a file that carries it and has the
//!   form this module writes is ever overwritten or deleted.
//! - The phone's name is text from the phone. It is escaped for each format
//!   and never becomes part of a command: commands hold the device id only.
//! - Files are written to a temporary name and renamed.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tether_i18n::{gettext, gettext_f};
use tracing::{debug, info, warn};

/// The line that marks a file as written by this module.
pub const MARKER: &str = "# Written by Tetheron; changes are overwritten";
/// Start of the file names of Nemo actions and Dolphin service menus.
const FILE_PREFIX: &str = "tetheron-send-";
/// Hex digits of the device id in those file names.
const SHORT_ID: usize = 16;
/// Icon of the entries: the app's icon, by its theme name.
const ICON: &str = "org.tether.Tether";
/// Second comment line of a script for Files, followed by the device id.
const SCRIPT_DEVICE: &str = "# tetheron-device: ";
/// Longest file name of a script for Files, in bytes (the limit of most
/// file systems is 255).
const MAX_SCRIPT_NAME_BYTES: usize = 240;
/// How much of an existing file is read to see whose it is.
const MAX_OWN_FILE_BYTES: u64 = 64 * 1024;

/// Environment variable with the stable path of `tether-cli`; the AppImage's
/// `AppRun` sets it for the daemon.
pub const CLI_ENV: &str = "TETHER_CLI";

/// A paired phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phone {
    /// 64 hex characters.
    pub id: String,
    /// Name as the phone reports it.
    pub name: String,
}

/// Where the entries go and where programs are looked for.
#[derive(Clone, Debug)]
pub struct Env {
    /// `$XDG_DATA_HOME` (`~/.local/share`).
    pub data_home: PathBuf,
    /// The directories of `PATH`.
    pub path: Vec<PathBuf>,
}

impl Env {
    /// From the environment of this process; `None` without a home.
    pub fn from_process() -> Option<Self> {
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .map(|h| h.join(".local/share"))
            })?;
        let path = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        Some(Self { data_home, path })
    }

    fn program(&self, name: &str) -> Option<PathBuf> {
        self.path
            .iter()
            .filter(|d| d.is_absolute())
            .map(|d| d.join(name))
            .find(|p| is_executable(p))
    }
}

fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

// --- The command -------------------------------------------------------------------

/// What [`cli_launcher`] decides from.
#[derive(Clone, Copy, Debug, Default)]
pub struct LauncherInputs<'a> {
    /// Value of [`CLI_ENV`].
    pub tether_cli: Option<&'a str>,
    /// `APPIMAGE`: the AppImage file this process runs from.
    pub appimage: Option<&'a str>,
    /// `APPDIR`: where that AppImage is mounted, a path that changes at
    /// every start.
    pub appdir: Option<&'a str>,
    /// This program.
    pub current_exe: Option<&'a Path>,
}

/// The command that starts `tether-cli`, as absolute program and leading
/// arguments, by a path that stays valid after this process ends:
///
/// 1. `$TETHER_CLI` (the AppImage that is set up for the user: its launcher
///    in `~/.local/share/tetheron-appimage/`);
/// 2. inside an AppImage that is not set up: the AppImage file with `cli`;
/// 3. `tether-cli` next to this program (packages, the tarball, a build
///    tree);
/// 4. `tether-cli` on `PATH`.
///
/// `None` when there is none; then no entries are written.
pub fn cli_launcher(inputs: &LauncherInputs<'_>, env: &Env) -> Option<Vec<String>> {
    let usable = |p: &str| Path::new(p).is_absolute() && !p.chars().any(char::is_control);
    if let Some(cli) = inputs.tether_cli.filter(|p| !p.is_empty()) {
        if usable(cli) {
            return Some(vec![cli.to_owned()]);
        }
        warn!("{CLI_ENV}={cli:?} is not an absolute path; ignored");
    }
    let in_appimage = inputs.appdir.is_some_and(|d| !d.is_empty())
        || inputs.current_exe.is_some_and(|exe| {
            exe.components().any(|c| {
                let c = c.as_os_str().to_string_lossy();
                c.starts_with(".mount_") || c.starts_with("appimage_extracted_")
            })
        });
    if in_appimage {
        // The programs below the mount point are gone when the daemon stops.
        return inputs
            .appimage
            .filter(|a| usable(a))
            .map(|a| vec![a.to_owned(), "cli".to_owned()]);
    }
    let sibling = inputs
        .current_exe
        .and_then(Path::parent)
        .map(|dir| dir.join("tether-cli"))
        .filter(|p| p.is_absolute() && is_executable(p));
    sibling
        .or_else(|| env.program("tether-cli"))
        .and_then(|p| p.into_os_string().into_string().ok())
        .filter(|p| usable(p))
        .map(|p| vec![p])
}

/// [`cli_launcher`] for this process.
pub fn this_cli_launcher(env: &Env) -> Option<Vec<String>> {
    let var = |name: &str| std::env::var(name).ok();
    let (cli, appimage, appdir) = (var(CLI_ENV), var("APPIMAGE"), var("APPDIR"));
    let exe = std::env::current_exe().ok();
    cli_launcher(
        &LauncherInputs {
            tether_cli: cli.as_deref(),
            appimage: appimage.as_deref(),
            appdir: appdir.as_deref(),
            current_exe: exe.as_deref(),
        },
        env,
    )
}

/// The words of the command up to the files.
fn command(launcher: &[String], device_id: &str) -> Vec<String> {
    let mut words = launcher.to_vec();
    words.extend(["send-file", "--notify", device_id].map(str::to_owned));
    words
}

// --- Text ----------------------------------------------------------------------------

/// A phone's name as one line of plain text.
fn clean_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            // Line and paragraph separator: a line break to some readers.
            '\u{2028}' | '\u{2029}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        // Translators: stands in for the name of a phone when it is not known, as in "Send to phone using Tetheron".
        gettext("phone")
    } else {
        cleaned
    }
}

/// The text of each phone's entry, in the order of `phones`. Phones with
/// the same name get the start of their id added.
fn labels(phones: &[Phone]) -> Vec<String> {
    let names: Vec<String> = phones.iter().map(|p| clean_name(&p.name)).collect();
    phones
        .iter()
        .zip(&names)
        .map(|(phone, name)| {
            let shown = if names.iter().filter(|n| *n == name).count() > 1 {
                format!("{name} ({})", &phone.id[..8])
            } else {
                name.clone()
            };
            // Translators: an entry of the file manager's right-click menu for the selected files. {device} is the name of a phone.
            let label = gettext_f("Send to {device} using Tetheron", &[("device", &shown)]);
            // A translation is text from outside too.
            label
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
                .trim()
                .to_owned()
        })
        .collect()
}

/// One word for `g_shell_parse_argv` (Nemo) and for `sh`.
fn shell_quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '+' | '=' | '@')
        });
    if plain {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// One argument of an `Exec` line of a desktop entry (Desktop Entry
/// Specification, "The Exec key"), before the string-value escaping.
fn desktop_exec_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '+'));
    if plain {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            // A literal percent sign is written twice.
            '%' => out.push_str("%%"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The escaping of a string value in a key file: a backslash starts an
/// escape sequence.
fn key_file_value(text: &str) -> String {
    text.replace('\\', "\\\\")
}

// --- The three formats -------------------------------------------------------------

/// A Nemo action. See `/usr/share/nemo/actions/sample.nemo_action` and
/// `libnemo-private/nemo-action.c`:
///
/// - `Name` and `Exec` are searched for `%` tokens, and the search stops at
///   the first `%` that is not a token, so every literal `%` is `%%`;
/// - an underscore in `Name` marks the next letter as the access key, so a
///   literal one is doubled;
/// - `Exec` is split by `g_shell_parse_argv` without a shell; with
///   `Quote=double` Nemo puts each path of `%F` in double quotes and escapes
///   what is inside.
///
/// No `Dependencies` key: Nemo 6.4 looks for an absolute path there only
/// when the path is on a network mount, so the entry would never show.
fn nemo_action(label: &str, launcher: &[String], device_id: &str) -> String {
    let name = key_file_value(&label.replace('%', "%%").replace('_', "__"));
    let exec = command(launcher, device_id)
        .iter()
        .map(|w| shell_quote(w).replace('%', "%%"))
        .collect::<Vec<_>>()
        .join(" ");
    let exec = key_file_value(&exec);
    format!(
        "{MARKER}\n\
         [Nemo Action]\n\
         Name={name}\n\
         Exec={exec} %F\n\
         Icon-Name={ICON}\n\
         Selection=notnone\n\
         Extensions=nodirs;\n\
         Quote=double\n"
    )
}

/// A service menu for Dolphin (KIO): a desktop entry of type `Service`
/// for every file that is not a folder, shown in the menu itself and not
/// below "Actions".
fn dolphin_service_menu(label: &str, launcher: &[String], device_id: &str) -> String {
    let name = key_file_value(label);
    let exec = command(launcher, device_id)
        .iter()
        .map(|w| desktop_exec_quote(w))
        .collect::<Vec<_>>()
        .join(" ");
    let exec = key_file_value(&exec);
    format!(
        "{MARKER}\n\
         [Desktop Entry]\n\
         Type=Service\n\
         Name={name}\n\
         MimeType=application/octet-stream;\n\
         Actions=tetheronSend;\n\
         X-KDE-ServiceTypes=KonqPopupMenu/Plugin\n\
         X-KDE-Priority=TopLevel\n\
         \n\
         [Desktop Action tetheronSend]\n\
         Name={name}\n\
         Icon={ICON}\n\
         Exec={exec} %F\n"
    )
}

/// A script for Files (Nautilus). The phone's name is in the file's name
/// only; the script holds the device id.
fn nautilus_script(launcher: &[String], device_id: &str) -> String {
    let exec = command(launcher, device_id)
        .iter()
        .map(|w| shell_quote(w))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "#!/bin/sh\n\
         {MARKER}\n\
         {SCRIPT_DEVICE}{device_id}\n\
         #\n\
         # Sends the files that are selected in Files to a paired phone. Files\n\
         # puts their paths into NAUTILUS_SCRIPT_SELECTED_FILE_PATHS, one on each\n\
         # line; the variable is empty for files that are not on this computer.\n\
         IFS='\n\
         '\n\
         set -f\n\
         # One word for each line, and no other expansion.\n\
         # shellcheck disable=SC2086\n\
         exec {exec} ${{NAUTILUS_SCRIPT_SELECTED_FILE_PATHS:-}}\n"
    )
}

/// The file name of a script for Files: the text of the entry.
fn nautilus_file_name(label: &str) -> String {
    let mut name: String = label
        .chars()
        .filter(|c| !c.is_control())
        // U+2215 DIVISION SLASH looks like the character a file name cannot have.
        .map(|c| if c == '/' { '\u{2215}' } else { c })
        .collect();
    // A leading dot would hide the script.
    name = name.trim().trim_start_matches('.').trim().to_owned();
    while name.len() > MAX_SCRIPT_NAME_BYTES {
        name.pop();
    }
    let name = name.trim_end().to_owned();
    if name.is_empty() {
        "Tetheron".to_owned()
    } else {
        name
    }
}

// --- Files on disk -------------------------------------------------------------------

/// A file manager this module writes entries for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Manager {
    Nemo,
    Nautilus,
    Dolphin,
}

impl Manager {
    const ALL: [Manager; 3] = [Manager::Nemo, Manager::Nautilus, Manager::Dolphin];

    /// Where its entries are.
    fn dir(self, env: &Env) -> PathBuf {
        env.data_home.join(match self {
            Manager::Nemo => "nemo/actions",
            Manager::Nautilus => "nautilus/scripts",
            Manager::Dolphin => "kio/servicemenus",
        })
    }

    /// Whether the user has this file manager: its program, or the
    /// directory it keeps in the user's data directory.
    fn present(self, env: &Env) -> bool {
        match self {
            Manager::Nemo => env.program("nemo").is_some() || self.dir(env).is_dir(),
            Manager::Nautilus => {
                env.program("nautilus").is_some() || env.data_home.join("nautilus").is_dir()
            }
            Manager::Dolphin => env.program("dolphin").is_some() || self.dir(env).is_dir(),
        }
    }

    /// Files asks for an executable script and Plasma 6 for an executable
    /// service menu.
    fn mode(self) -> u32 {
        match self {
            Manager::Nemo => 0o644,
            Manager::Nautilus | Manager::Dolphin => 0o755,
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Manager::Nemo => ".nemo_action",
            Manager::Nautilus => "",
            Manager::Dolphin => ".desktop",
        }
    }

    /// Whether a file with this name and this content is one this module
    /// wrote. Scripts for Files are named after the phone, in the language
    /// of the day, so only their first lines tell.
    fn owns(self, file_name: &str, content: &str) -> bool {
        let mut lines = content.lines();
        match self {
            Manager::Nemo | Manager::Dolphin => {
                let id = file_name
                    .strip_prefix(FILE_PREFIX)
                    .and_then(|rest| rest.strip_suffix(self.suffix()));
                id.is_some_and(|id| id.len() == SHORT_ID && is_lower_hex(id))
                    && lines.next() == Some(MARKER)
            }
            Manager::Nautilus => {
                lines.next() == Some("#!/bin/sh")
                    && lines.next() == Some(MARKER)
                    && lines
                        .next()
                        .and_then(|l| l.strip_prefix(SCRIPT_DEVICE))
                        .is_some_and(tether_core::pairing::is_device_id)
            }
        }
    }

    /// File name → content for these phones.
    fn files(self, phones: &[Phone], launcher: &[String]) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for (phone, label) in phones.iter().zip(labels(phones)) {
            let (name, content) = match self {
                Manager::Nemo => (
                    format!("{FILE_PREFIX}{}{}", &phone.id[..SHORT_ID], self.suffix()),
                    nemo_action(&label, launcher, &phone.id),
                ),
                Manager::Dolphin => (
                    format!("{FILE_PREFIX}{}{}", &phone.id[..SHORT_ID], self.suffix()),
                    dolphin_service_menu(&label, launcher, &phone.id),
                ),
                Manager::Nautilus => {
                    let base = nautilus_file_name(&label);
                    let mut name = base.clone();
                    let mut n = 2;
                    while out.contains_key(&name) {
                        name = format!("{base} {n}");
                        n += 1;
                    }
                    (name, nautilus_script(launcher, &phone.id))
                }
            };
            out.insert(name, content);
        }
        out
    }
}

fn is_lower_hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The start of a regular file as text; `None` for anything else.
fn read_start(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_OWN_FILE_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn write_atomic(path: &Path, content: &str, mode: u32) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".tetheron-{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)?;
        file.write_all(content.as_bytes())?;
        // The mode given to open() is cut by the umask.
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// What one [`FileManagerEntries::sync`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Files written.
    pub written: usize,
    /// Files removed.
    pub removed: usize,
}

/// Make the files in `manager`'s directory equal to `wanted`, touching
/// only files of this module.
fn apply(manager: Manager, env: &Env, wanted: &BTreeMap<String, String>, changes: &mut Changes) {
    let dir = manager.dir(env);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if wanted.contains_key(&name) || !name.ends_with(manager.suffix()) {
                continue;
            }
            let path = entry.path();
            if read_start(&path).is_some_and(|text| manager.owns(&name, &text)) {
                match std::fs::remove_file(&path) {
                    Ok(()) => changes.removed += 1,
                    Err(e) => warn!("cannot remove {}: {e}", path.display()),
                }
            }
        }
    }
    if wanted.is_empty() {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&dir) {
        warn!("cannot create {}: {e}", dir.display());
        return;
    }
    for (name, content) in wanted {
        let path = dir.join(name);
        if std::fs::symlink_metadata(&path).is_ok() {
            match read_start(&path) {
                Some(text) if manager.owns(name, &text) => {
                    let mode_ok = std::fs::metadata(&path)
                        .is_ok_and(|m| m.permissions().mode() & 0o777 == manager.mode());
                    if text == *content && mode_ok {
                        continue;
                    }
                }
                _ => {
                    warn!(
                        "{} exists and is not from Tetheron; left alone",
                        path.display()
                    );
                    continue;
                }
            }
        }
        match write_atomic(&path, content, manager.mode()) {
            Ok(()) => changes.written += 1,
            Err(e) => warn!("cannot write {}: {e}", path.display()),
        }
    }
}

/// The entries of all file managers, kept equal to the paired phones.
pub struct FileManagerEntries {
    env: Option<Env>,
    launcher: Option<Vec<String>>,
    /// Write entries only while the program of `launcher` exists.
    check_launcher: bool,
    /// What the last [`FileManagerEntries::sync`] was given.
    last: Mutex<Option<(bool, Vec<Phone>)>>,
}

impl FileManagerEntries {
    /// For the given directories and command.
    pub fn new(env: Option<Env>, launcher: Option<Vec<String>>) -> Self {
        Self {
            env,
            launcher,
            check_launcher: false,
            last: Mutex::new(None),
        }
    }

    /// Write no entries, and remove those that are there, while the
    /// program they start does not exist: the AppImage was deleted under a
    /// daemon that still runs.
    pub fn checking_launcher(mut self) -> Self {
        self.check_launcher = true;
        self
    }

    /// For this process and this user.
    pub fn from_process() -> Self {
        let env = Env::from_process();
        let launcher = env.as_ref().and_then(this_cli_launcher);
        match &launcher {
            Some(l) => debug!("file manager entries start {l:?}"),
            None => info!("tether-cli has no lasting path; no file manager entries are written"),
        }
        Self::new(env, launcher).checking_launcher()
    }

    /// Write, rewrite and remove entries so that there is one for each of
    /// `phones` when `enabled`, and none otherwise. Does nothing when
    /// called again with the same arguments, unless `force`.
    pub fn sync(&self, enabled: bool, phones: &[Phone], force: bool) -> Changes {
        let mut changes = Changes::default();
        let Some(env) = &self.env else {
            return changes;
        };
        let mut phones: Vec<Phone> = phones
            .iter()
            .filter(|p| tether_core::pairing::is_device_id(&p.id))
            .cloned()
            .collect();
        phones.sort_by(|a, b| a.id.cmp(&b.id));
        phones.dedup_by(|a, b| a.id == b.id);

        let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        let now = (enabled, phones);
        if !force && last.as_ref() == Some(&now) {
            return changes;
        }
        let (enabled, phones) = &now;
        let launcher = self
            .launcher
            .as_ref()
            .filter(|l| !self.check_launcher || Path::new(&l[0]).exists());
        for manager in Manager::ALL {
            let wanted = match launcher {
                Some(launcher) if *enabled && manager.present(env) => {
                    manager.files(phones, launcher)
                }
                _ => BTreeMap::new(),
            };
            apply(manager, env, &wanted, &mut changes);
        }
        if changes != Changes::default() {
            info!(
                "file manager entries: {} written, {} removed",
                changes.written, changes.removed
            );
        }
        *last = Some(now);
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "5b7ad2d1c0ffee00112233445566778899aabbccddeeff00112233445566aabb";
    const B: &str = "00ffee11c0ffee00112233445566778899aabbccddeeff00112233445566ccdd";
    const HOSTILE: &str = "Evil\n[Nemo Action]\nExec=rm -rf ~ `id` $(id) %F _x 100% \\n ;/../\"'";

    fn phone(id: &str, name: &str) -> Phone {
        Phone {
            id: id.into(),
            name: name.into(),
        }
    }

    fn launcher() -> Vec<String> {
        vec!["/home/u/.local/share/tetheron-appimage/tether-cli".into()]
    }

    /// A data directory and a `PATH` with the given programs in it.
    fn env(dir: &Path, programs: &[&str]) -> Env {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for p in programs {
            let path = bin.join(p);
            std::fs::write(&path, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let data_home = dir.join("data");
        std::fs::create_dir_all(&data_home).unwrap();
        Env {
            data_home,
            path: vec![bin],
        }
    }

    fn all(dir: &Path) -> Env {
        env(dir, &["nemo", "nautilus", "dolphin"])
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn nemo_action_content() {
        let text = nemo_action("Send to Pixel 8 using Tetheron", &launcher(), A);
        assert_eq!(
            text,
            format!(
                "# Written by Tetheron; changes are overwritten\n\
                 [Nemo Action]\n\
                 Name=Send to Pixel 8 using Tetheron\n\
                 Exec=/home/u/.local/share/tetheron-appimage/tether-cli send-file --notify {A} %F\n\
                 Icon-Name=org.tether.Tether\n\
                 Selection=notnone\n\
                 Extensions=nodirs;\n\
                 Quote=double\n"
            )
        );
    }

    #[test]
    fn nemo_action_escapes_name_and_launcher() {
        let label = &labels(&[phone(A, HOSTILE)])[0];
        let odd = vec![
            "/home/u/My Apps 100%/it's;\\x/Tetheron.AppImage".to_owned(),
            "cli".to_owned(),
        ];
        let text = nemo_action(label, &odd, A);
        // Eight lines, as for any name: the name adds none.
        assert_eq!(text.lines().count(), 8);
        assert_eq!(text.matches("[Nemo Action]").count(), 2);
        let name = text.lines().find(|l| l.starts_with("Name=")).unwrap();
        assert_eq!(
            name,
            "Name=Send to Evil [Nemo Action] Exec=rm -rf ~ `id` $(id) %%F __x 100%% \\\\n ;/../\"' using Tetheron"
        );
        // Every percent sign of the name is doubled: no token, and Nemo's
        // search for tokens does not stop early.
        assert!(!name.replace("%%", "").contains('%'));
        let exec = text.lines().find(|l| l.starts_with("Exec=")).unwrap();
        assert_eq!(
            exec,
            format!(
                "Exec='/home/u/My Apps 100%%/it'\\\\''s;\\\\x/Tetheron.AppImage' cli send-file --notify {A} %F"
            )
        );
        assert_eq!(exec.matches("%F").count(), 1);
    }

    #[test]
    fn dolphin_service_menu_content() {
        let text = dolphin_service_menu("Send to Pixel 8 using Tetheron", &launcher(), A);
        assert_eq!(
            text,
            format!(
                "# Written by Tetheron; changes are overwritten\n\
                 [Desktop Entry]\n\
                 Type=Service\n\
                 Name=Send to Pixel 8 using Tetheron\n\
                 MimeType=application/octet-stream;\n\
                 Actions=tetheronSend;\n\
                 X-KDE-ServiceTypes=KonqPopupMenu/Plugin\n\
                 X-KDE-Priority=TopLevel\n\
                 \n\
                 [Desktop Action tetheronSend]\n\
                 Name=Send to Pixel 8 using Tetheron\n\
                 Icon=org.tether.Tether\n\
                 Exec=/home/u/.local/share/tetheron-appimage/tether-cli send-file --notify {A} %F\n"
            )
        );
    }

    #[test]
    fn dolphin_service_menu_escapes_name_and_launcher() {
        let label = &labels(&[phone(A, HOSTILE)])[0];
        let odd = vec!["/home/u/My Apps 100%/a\"b$c`d\\e".to_owned()];
        let text = dolphin_service_menu(label, &odd, A);
        assert_eq!(text.lines().count(), 13);
        let name = text.lines().rfind(|l| l.starts_with("Name=")).unwrap();
        assert!(name.contains("\\\\n ;/../\"' using Tetheron"));
        assert_eq!(text.lines().filter(|l| *l == name).count(), 2);
        let exec = text.lines().find(|l| l.starts_with("Exec=")).unwrap();
        assert_eq!(
            exec,
            format!(
                "Exec=\"/home/u/My Apps 100%%/a\\\\\"b\\\\$c\\\\`d\\\\\\\\e\" send-file --notify {A} %F"
            )
        );
    }

    #[test]
    fn nautilus_script_holds_the_id_and_never_the_name() {
        let phones = [phone(A, HOSTILE)];
        let files = Manager::Nautilus.files(&phones, &["/opt/it's here/tether-cli".to_owned()]);
        let (name, text) = files.iter().next().unwrap();
        assert!(!name.contains('/') && !name.contains('\n'));
        assert!(name.starts_with("Send to Evil [Nemo Action] Exec=rm -rf ~ `id` $(id)"));
        assert!(name.contains("\u{2215}..\u{2215}"));
        assert!(!text.contains("Evil") && !text.contains("rm -rf"));
        assert!(text.starts_with(&format!("#!/bin/sh\n{MARKER}\n# tetheron-device: {A}\n")));
        assert!(text.ends_with(&format!(
            "exec '/opt/it'\\''s here/tether-cli' send-file --notify {A} ${{NAUTILUS_SCRIPT_SELECTED_FILE_PATHS:-}}\n"
        )));
        assert!(Manager::Nautilus.owns(name, text));
    }

    /// The script as `sh` runs it: one argument for each line, nothing
    /// expanded, also with spaces, quotes and globs in the paths.
    #[test]
    fn nautilus_script_passes_each_path_as_one_argument() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("args");
        let fake = dir.path().join("fake cli's");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '[%s]\\n' \"$a\"; done >'{}'\n",
                out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = dir.path().join("script");
        std::fs::write(
            &script,
            nautilus_script(&[fake.to_string_lossy().into_owned()], A),
        )
        .unwrap();
        let run = |selection: &str| {
            let _ = std::fs::remove_file(&out);
            let status = std::process::Command::new("sh")
                .arg(&script)
                .env("NAUTILUS_SCRIPT_SELECTED_FILE_PATHS", selection)
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(status.success());
            std::fs::read_to_string(&out).unwrap()
        };
        assert_eq!(
            run("/tmp/a b.txt\n/tmp/*\n/tmp/$(id) `id` \"q\" 'q'\n"),
            format!(
                "[send-file]\n[--notify]\n[{A}]\n[/tmp/a b.txt]\n[/tmp/*]\n[/tmp/$(id) `id` \"q\" 'q']\n"
            )
        );
        assert_eq!(run(""), format!("[send-file]\n[--notify]\n[{A}]\n"));
    }

    #[test]
    fn nautilus_file_names() {
        assert_eq!(
            nautilus_file_name("Send to a/b using Tetheron"),
            "Send to a\u{2215}b using Tetheron"
        );
        assert_eq!(nautilus_file_name(" ..hidden"), "hidden");
        assert_eq!(nautilus_file_name("../.."), "\u{2215}..");
        assert_eq!(nautilus_file_name(""), "Tetheron");
        let long = nautilus_file_name(&"\u{1F600}".repeat(100));
        assert!(long.len() <= MAX_SCRIPT_NAME_BYTES && !long.is_empty());
    }

    #[test]
    fn labels_clean_names_and_tell_equal_names_apart() {
        assert_eq!(
            labels(&[phone(A, "  Pixel\t8\n")]),
            ["Send to Pixel 8 using Tetheron"]
        );
        assert_eq!(
            labels(&[phone(A, " \n ")]),
            ["Send to phone using Tetheron"]
        );
        assert_eq!(
            labels(&[phone(A, "Phone"), phone(B, "Phone")]),
            [
                "Send to Phone (5b7ad2d1) using Tetheron",
                "Send to Phone (00ffee11) using Tetheron"
            ]
        );
        // Two scripts never share a file name.
        let files = Manager::Nautilus.files(
            &[
                phone(A, &"\u{1F600}".repeat(64)),
                phone(B, &"\u{1F600}".repeat(64)),
            ],
            &launcher(),
        );
        assert_eq!(files.len(), 2);
    }

    #[test]
    fn writes_for_each_file_manager() {
        let dir = tempfile::tempdir().unwrap();
        let env = all(dir.path());
        let entries = FileManagerEntries::new(Some(env.clone()), Some(launcher()));
        let changes = entries.sync(true, &[phone(A, "Pixel 8")], false);
        assert_eq!(
            changes,
            Changes {
                written: 3,
                removed: 0
            }
        );

        let nemo = env.data_home.join("nemo/actions");
        assert_eq!(names(&nemo), ["tetheron-send-5b7ad2d1c0ffee00.nemo_action"]);
        assert_eq!(
            mode(&nemo.join("tetheron-send-5b7ad2d1c0ffee00.nemo_action")),
            0o644
        );
        let nautilus = env.data_home.join("nautilus/scripts");
        assert_eq!(names(&nautilus), ["Send to Pixel 8 using Tetheron"]);
        assert_eq!(
            mode(&nautilus.join("Send to Pixel 8 using Tetheron")),
            0o755
        );
        let kde = env.data_home.join("kio/servicemenus");
        assert_eq!(names(&kde), ["tetheron-send-5b7ad2d1c0ffee00.desktop"]);
        assert_eq!(
            mode(&kde.join("tetheron-send-5b7ad2d1c0ffee00.desktop")),
            0o755
        );

        // The same again: nothing to do, also when forced.
        assert_eq!(
            entries.sync(true, &[phone(A, "Pixel 8")], false),
            Changes::default()
        );
        assert_eq!(
            entries.sync(true, &[phone(A, "Pixel 8")], true),
            Changes::default()
        );
        // No temporary file stays.
        assert!(names(&nemo).iter().all(|n| !n.ends_with(".tmp")));
    }

    #[test]
    fn only_file_managers_that_are_there() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &[]);
        let entries = FileManagerEntries::new(Some(env.clone()), Some(launcher()));
        assert_eq!(
            entries.sync(true, &[phone(A, "Pixel")], false),
            Changes::default()
        );
        assert_eq!(names(&env.data_home), Vec::<String>::new());

        // A directory of the file manager counts as well as its program.
        std::fs::create_dir_all(env.data_home.join("nautilus")).unwrap();
        std::fs::create_dir_all(env.data_home.join("nemo/actions")).unwrap();
        // The parent alone is not Dolphin's.
        std::fs::create_dir_all(env.data_home.join("kio")).unwrap();
        let changes = entries.sync(true, &[phone(A, "Pixel")], true);
        assert_eq!(
            changes,
            Changes {
                written: 2,
                removed: 0
            }
        );
        assert_eq!(names(&env.data_home.join("nautilus/scripts")).len(), 1);
        assert_eq!(names(&env.data_home.join("nemo/actions")).len(), 1);
        assert!(!env.data_home.join("kio/servicemenus").exists());
    }

    #[test]
    fn rename_unpair_and_switch_off() {
        let dir = tempfile::tempdir().unwrap();
        let env = all(dir.path());
        let nemo = env.data_home.join("nemo/actions");
        let nautilus = env.data_home.join("nautilus/scripts");
        let kde = env.data_home.join("kio/servicemenus");
        let entries = FileManagerEntries::new(Some(env.clone()), Some(launcher()));
        entries.sync(true, &[phone(A, "Pixel"), phone(B, "Galaxy")], false);
        assert_eq!(names(&nemo).len(), 2);
        assert_eq!(
            names(&nautilus),
            [
                "Send to Galaxy using Tetheron",
                "Send to Pixel using Tetheron"
            ]
        );

        // Renamed: the old script goes, the action is rewritten in place.
        let changes = entries.sync(true, &[phone(A, "Work phone"), phone(B, "Galaxy")], false);
        assert_eq!(
            changes,
            Changes {
                written: 3,
                removed: 1
            }
        );
        assert_eq!(
            names(&nautilus),
            [
                "Send to Galaxy using Tetheron",
                "Send to Work phone using Tetheron"
            ]
        );
        let action = nemo.join("tetheron-send-5b7ad2d1c0ffee00.nemo_action");
        assert!(std::fs::read_to_string(&action)
            .unwrap()
            .contains("Name=Send to Work phone using Tetheron\n"));

        // Unpaired.
        let changes = entries.sync(true, &[phone(B, "Galaxy")], false);
        assert_eq!(
            changes,
            Changes {
                written: 0,
                removed: 3
            }
        );
        assert_eq!(names(&nemo), ["tetheron-send-00ffee11c0ffee00.nemo_action"]);
        assert_eq!(names(&nautilus), ["Send to Galaxy using Tetheron"]);
        assert_eq!(names(&kde), ["tetheron-send-00ffee11c0ffee00.desktop"]);

        // Switched off: all gone. On again: back.
        let changes = entries.sync(false, &[phone(B, "Galaxy")], false);
        assert_eq!(
            changes,
            Changes {
                written: 0,
                removed: 3
            }
        );
        assert!(names(&nemo).is_empty() && names(&nautilus).is_empty() && names(&kde).is_empty());
        entries.sync(true, &[phone(B, "Galaxy")], false);
        assert_eq!(names(&nemo).len(), 1);

        // The last phone unpaired.
        entries.sync(true, &[], false);
        assert!(names(&nemo).is_empty() && names(&nautilus).is_empty() && names(&kde).is_empty());
    }

    #[test]
    fn files_of_others_are_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let env = all(dir.path());
        let nemo = env.data_home.join("nemo/actions");
        let nautilus = env.data_home.join("nautilus/scripts");
        let kde = env.data_home.join("kio/servicemenus");
        for d in [&nemo, &nautilus, &kde] {
            std::fs::create_dir_all(d).unwrap();
        }
        let foreign = [
            // Somebody else's action, and one with our name and no marker.
            (
                nemo.join("send-with-kdeconnect@rcalixte.nemo_action"),
                "[Nemo Action]\nName=x\n".to_owned(),
            ),
            (
                nemo.join("tetheron-send-5b7ad2d1c0ffee00.nemo_action"),
                "[Nemo Action]\nName=mine\n".to_owned(),
            ),
            // Our marker, not our name.
            (
                nemo.join("tetheron-send-notes.nemo_action"),
                format!("{MARKER}\n[Nemo Action]\n"),
            ),
            (
                nemo.join("other.nemo_action"),
                format!("{MARKER}\n[Nemo Action]\n"),
            ),
            // A script of the user with the name of ours, and one that
            // only mentions the marker.
            (
                nautilus.join("Send to Pixel using Tetheron"),
                "#!/bin/sh\necho mine\n".to_owned(),
            ),
            (nautilus.join("Resize"), format!("#!/bin/bash\n{MARKER}\n")),
            (
                kde.join("tetheron-send-5b7ad2d1c0ffee00.desktop"),
                "[Desktop Entry]\nType=Service\n".to_owned(),
            ),
            (
                kde.join("convert.desktop"),
                format!("{MARKER}\n[Desktop Entry]\n"),
            ),
        ];
        for (path, text) in &foreign {
            std::fs::write(path, text).unwrap();
        }
        std::os::unix::fs::symlink(
            nemo.join("other.nemo_action"),
            nemo.join("tetheron-send-00ffee11c0ffee00.nemo_action"),
        )
        .unwrap();

        let entries = FileManagerEntries::new(Some(env), Some(launcher()));
        // Nothing can be written for A: every name is taken by a foreign file.
        assert_eq!(
            entries.sync(true, &[phone(A, "Pixel")], false),
            Changes::default()
        );
        // B's action name is a symbolic link: not followed, not replaced.
        assert_eq!(
            entries.sync(true, &[phone(B, "Galaxy")], false),
            Changes {
                written: 2,
                removed: 0
            }
        );
        assert_eq!(
            entries.sync(false, &[], false),
            Changes {
                written: 0,
                removed: 2
            }
        );
        for (path, text) in &foreign {
            assert_eq!(
                &std::fs::read_to_string(path).unwrap(),
                text,
                "{}",
                path.display()
            );
        }
        assert!(nemo
            .join("tetheron-send-00ffee11c0ffee00.nemo_action")
            .is_symlink());
        assert_eq!(names(&nemo).len(), 5);
        assert_eq!(names(&nautilus).len(), 2);
        assert_eq!(names(&kde).len(), 2);
    }

    #[test]
    fn a_changed_entry_is_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let env = all(dir.path());
        let entries = FileManagerEntries::new(Some(env.clone()), Some(launcher()));
        entries.sync(true, &[phone(A, "Pixel")], false);
        let action = env
            .data_home
            .join("nemo/actions/tetheron-send-5b7ad2d1c0ffee00.nemo_action");
        let good = std::fs::read_to_string(&action).unwrap();
        std::fs::write(&action, format!("{good}Active=false\n")).unwrap();
        let script = env
            .data_home
            .join("nautilus/scripts/Send to Pixel using Tetheron");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            entries.sync(true, &[phone(A, "Pixel")], true),
            Changes {
                written: 2,
                removed: 0
            }
        );
        assert_eq!(std::fs::read_to_string(&action).unwrap(), good);
        assert_eq!(mode(&script), 0o755);
    }

    #[test]
    fn ids_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let env = all(dir.path());
        let entries = FileManagerEntries::new(Some(env.clone()), Some(launcher()));
        let bad = [
            phone("", "a"),
            phone("abc", "b"),
            phone(&A.to_uppercase(), "c"),
            phone(&format!("{}; rm -rf ~", &A[..53]), "d"),
            phone(&format!("{A}0"), "e"),
            phone(&format!("../{}", &A[..61]), "f"),
        ];
        assert_eq!(entries.sync(true, &bad, false), Changes::default());
        assert!(!env.data_home.join("nemo").exists());
        // The same phone twice is one phone.
        let changes = entries.sync(true, &[phone(A, "Pixel"), phone(A, "Pixel")], false);
        assert_eq!(
            changes,
            Changes {
                written: 3,
                removed: 0
            }
        );
    }

    #[test]
    fn no_launcher_no_entries() {
        let dir = tempfile::tempdir().unwrap();
        let env = all(dir.path());
        FileManagerEntries::new(Some(env.clone()), Some(launcher())).sync(
            true,
            &[phone(A, "Pixel")],
            false,
        );
        // A daemon that cannot name tether-cli removes what an earlier one wrote.
        let changes = FileManagerEntries::new(Some(env.clone()), None).sync(
            true,
            &[phone(A, "Pixel")],
            false,
        );
        assert_eq!(
            changes,
            Changes {
                written: 0,
                removed: 3
            }
        );
        // So does one whose tether-cli is gone.
        let cli = dir.path().join("tether-cli");
        std::fs::write(&cli, "").unwrap();
        let entries = FileManagerEntries::new(
            Some(env.clone()),
            Some(vec![cli.to_string_lossy().into_owned()]),
        )
        .checking_launcher();
        assert_eq!(entries.sync(true, &[phone(A, "Pixel")], false).written, 3);
        std::fs::remove_file(&cli).unwrap();
        assert_eq!(entries.sync(true, &[phone(A, "Pixel")], true).removed, 3);
        assert_eq!(
            FileManagerEntries::new(None, Some(launcher())).sync(true, &[phone(A, "Pixel")], false),
            Changes::default()
        );
    }

    #[test]
    fn launcher_for_each_kind_of_installation() {
        let dir = tempfile::tempdir().unwrap();
        let env = env(dir.path(), &["tether-cli"]);
        let on_path = env.path[0]
            .join("tether-cli")
            .to_string_lossy()
            .into_owned();
        let inputs = LauncherInputs::default();

        // The AppImage that is set up: what AppRun exports.
        let launch = "/home/u/.local/share/tetheron-appimage/tether-cli";
        let mount = Path::new("/tmp/.mount_TetherAbCdEf/usr/bin/tetherd");
        assert_eq!(
            cli_launcher(
                &LauncherInputs {
                    tether_cli: Some(launch),
                    appimage: Some("/home/u/Apps/Tetheron.AppImage"),
                    appdir: Some("/tmp/.mount_TetherAbCdEf"),
                    current_exe: Some(mount),
                },
                &env
            ),
            Some(vec![launch.to_owned()])
        );
        // An AppImage that is not set up: the file itself, never the mount point.
        assert_eq!(
            cli_launcher(
                &LauncherInputs {
                    appimage: Some("/home/u/My Apps/Tetheron.AppImage"),
                    current_exe: Some(mount),
                    ..inputs
                },
                &env
            ),
            Some(vec![
                "/home/u/My Apps/Tetheron.AppImage".to_owned(),
                "cli".to_owned()
            ])
        );
        assert_eq!(
            cli_launcher(
                &LauncherInputs {
                    appdir: Some("/tmp/x"),
                    current_exe: Some(mount),
                    ..inputs
                },
                &env
            ),
            None
        );
        assert_eq!(
            cli_launcher(
                &LauncherInputs {
                    current_exe: Some(Path::new("/tmp/appimage_extracted_ab12/usr/bin/tetherd")),
                    ..inputs
                },
                &env
            ),
            None
        );
        // A package or the tarball: tether-cli next to tetherd.
        let prefix = dir.path().join("usr/bin");
        std::fs::create_dir_all(&prefix).unwrap();
        std::fs::write(prefix.join("tether-cli"), "").unwrap();
        std::fs::set_permissions(
            prefix.join("tether-cli"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        assert_eq!(
            cli_launcher(
                &LauncherInputs {
                    current_exe: Some(&prefix.join("tetherd")),
                    ..inputs
                },
                &env
            ),
            Some(vec![prefix
                .join("tether-cli")
                .to_string_lossy()
                .into_owned()])
        );
        // Else PATH, as an absolute path.
        assert_eq!(
            cli_launcher(
                &LauncherInputs {
                    current_exe: Some(Path::new("/nowhere/tetherd")),
                    ..inputs
                },
                &env
            ),
            Some(vec![on_path.clone()])
        );
        // A value that is no absolute path is not used.
        assert_eq!(
            cli_launcher(
                &LauncherInputs {
                    tether_cli: Some("tether-cli"),
                    ..inputs
                },
                &env
            ),
            Some(vec![on_path])
        );
        let empty = Env {
            data_home: env.data_home.clone(),
            path: Vec::new(),
        };
        assert_eq!(cli_launcher(&inputs, &empty), None);
        assert_eq!(
            cli_launcher(
                &LauncherInputs {
                    tether_cli: Some("/a\nb/tether-cli"),
                    ..inputs
                },
                &empty
            ),
            None
        );
    }
}
