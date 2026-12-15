// SPDX-License-Identifier: GPL-3.0-or-later
//! "Pin to desktop": a launcher entry per phone app in
//! `$XDG_DATA_HOME/applications/tether-<device8>-<package>.desktop` that runs
//! `tether --app <device id> <package>`, with a copy of the app's icon under
//! `$XDG_DATA_HOME/icons/hicolor/128x128/apps/`. The file's existence is the
//! pinned state; nothing else is stored.
//!
//! The functions that build names and file content are pure and unit tested;
//! the few that touch the file system take the data directory as an argument.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::backend::apps::valid_package;
use crate::i18n::{gettext, gettext_f};

/// Everything that goes into a launcher entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinSpec {
    /// The app's label on the phone.
    pub label: String,
    pub phone_name: String,
    pub device_id: String,
    pub package: String,
    /// Program and leading arguments (`["tether"]`, or a development binary
    /// with `--mock`).
    pub exec: Vec<String>,
    /// Absolute path of the icon copy, if the app has an icon.
    pub icon: Option<String>,
}

/// First eight characters of a device id, reduced to `[a-z0-9]`.
pub fn device8(device_id: &str) -> String {
    device_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// `tether-<device8>-<package>`: the entry's file stem, its icon's file stem
/// and the window class of the app's window, so docks group it on its own.
pub fn entry_id(device_id: &str, package: &str) -> Option<String> {
    let dev = device8(device_id);
    (valid_package(package) && !dev.is_empty()).then(|| format!("tether-{dev}-{package}"))
}

pub fn desktop_file_name(device_id: &str, package: &str) -> Option<String> {
    entry_id(device_id, package).map(|id| format!("{id}.desktop"))
}

/// The package a launcher file of this device stands for.
pub fn package_from_file_name(file_name: &str, device_id: &str) -> Option<String> {
    let prefix = format!("tether-{}-", device8(device_id));
    let package = file_name.strip_prefix(&prefix)?.strip_suffix(".desktop")?;
    valid_package(package).then(|| package.to_owned())
}

/// Escape a string value of a desktop entry (`Name`, `Comment`, …).
pub(crate) fn escape_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.trim().to_owned()
}

/// Quote one argument for an `Exec` line (Desktop Entry Specification, "The
/// Exec key"), before the string-value escaping.
fn quote_exec_arg(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '+'));
    let mut out = String::with_capacity(arg.len() + 2);
    if plain {
        out.push_str(arg);
    } else {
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
    }
    out
}

/// The `Exec` value: `<program> [args] --app <device id> <package>`.
pub fn exec_line(spec: &PinSpec) -> String {
    let mut args: Vec<String> = spec.exec.iter().map(|a| quote_exec_arg(a)).collect();
    args.push("--app".into());
    args.push(quote_exec_arg(&spec.device_id));
    args.push(quote_exec_arg(&spec.package));
    // Quoting comes first, then the escaping every string value gets.
    args.join(" ").replace('\\', "\\\\")
}

/// The launcher file's content, `None` for a package or device id that must
/// not reach a command line.
pub fn desktop_entry(spec: &PinSpec) -> Option<String> {
    let id = entry_id(&spec.device_id, &spec.package)?;
    if spec.exec.is_empty()
        || !spec
            .device_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let label = escape_value(&spec.label);
    let name = if label.is_empty() {
        spec.package.clone()
    } else {
        label
    };
    let phone = escape_value(&spec.phone_name);
    let mut out = String::new();
    out.push_str("[Desktop Entry]\n");
    out.push_str("Type=Application\n");
    out.push_str("Version=1.5\n");
    out.push_str(&format!("Name={name}\n"));
    let comment = if phone.is_empty() {
        // Translators: description of a phone app in the computer's app
        // menu, when the phone has no name.
        gettext("On your phone")
    } else {
        // Translators: description of a phone app in the computer's app
        // menu; {phone} is the name of the phone the app is on.
        gettext_f("On {phone}", &[("phone", &spec.phone_name.trim())])
    };
    out.push_str(&format!("Comment={}\n", escape_value(&comment)));
    out.push_str(&format!("Exec={}\n", exec_line(spec)));
    if let Some(icon) = spec.icon.as_deref().filter(|i| !i.is_empty()) {
        out.push_str(&format!("Icon={}\n", escape_value(icon)));
    } else {
        out.push_str("Icon=org.tether.Tether\n");
    }
    out.push_str("Terminal=false\n");
    out.push_str("Categories=Utility;\n");
    out.push_str("Keywords=phone;android;tether;\n");
    out.push_str("StartupNotify=true\n");
    out.push_str(&format!("StartupWMClass={id}\n"));
    out.push_str(&format!("X-Tether-Device={}\n", spec.device_id));
    out.push_str(&format!("X-Tether-Package={}\n", spec.package));
    Some(out)
}

/// Environment variable with the program that starts this app again. The
/// AppImage's `AppRun` sets it to a stable launcher: the running binary is
/// under a mount point that is gone after exit.
pub const APP_ENV: &str = "TETHER_APP";

/// The program for `Exec` lines written by this app (launcher entries of
/// pinned apps, the autostart entry): `launcher` (the value of
/// [`APP_ENV`]) when it is set and not empty; else plain `tether` for an
/// installed build (`/usr`, `/app`); else the running development binary.
pub fn launcher_program(launcher: Option<&str>, current_exe: Option<&Path>) -> String {
    if let Some(launcher) = launcher.filter(|l| !l.is_empty()) {
        return launcher.to_owned();
    }
    match current_exe {
        Some(p) if p.is_absolute() && !p.starts_with("/usr") && !p.starts_with("/app") => {
            p.to_string_lossy().into_owned()
        }
        _ => "tether".to_owned(),
    }
}

/// [`launcher_program`] for this process.
pub fn this_launcher_program() -> String {
    launcher_program(
        std::env::var(APP_ENV).ok().as_deref(),
        std::env::current_exe().ok().as_deref(),
    )
}

/// An `Exec` value: `program` and `args`, each quoted where needed, with
/// the escaping every string value of a desktop entry gets.
pub fn exec_value(program: &str, args: &[&str]) -> String {
    let mut parts = vec![quote_exec_arg(program)];
    parts.extend(args.iter().map(|a| quote_exec_arg(a)));
    // Quoting comes first, then the string-value escaping.
    parts.join(" ").replace('\\', "\\\\")
}

/// How to start this app again (with `--mock` when it runs against the
/// mock): see [`launcher_program`].
pub fn exec_command(program: String, mock: bool) -> Vec<String> {
    let mut exec = vec![program];
    if mock {
        exec.push("--mock".into());
    }
    exec
}

// --- File system ------------------------------------------------------------------

/// `$XDG_DATA_HOME` (`~/.local/share`).
pub fn data_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.data_dir().to_path_buf())
}

fn applications_dir(data: &Path) -> PathBuf {
    data.join("applications")
}

fn icons_dir(data: &Path) -> PathBuf {
    data.join("icons/hicolor/128x128/apps")
}

/// Where the icon copy of an entry lives.
pub fn icon_path(data: &Path, device_id: &str, package: &str) -> Option<PathBuf> {
    entry_id(device_id, package).map(|id| icons_dir(data).join(format!("{id}.png")))
}

/// Write the launcher entry (and copy `icon_source` next to the icon theme).
/// `spec.icon` is filled in here.
pub fn pin(data: &Path, mut spec: PinSpec, icon_source: Option<&Path>) -> io::Result<PathBuf> {
    // Translators: an error, shown after "Could not update the app menu: ".
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, gettext("not a valid app"));
    let file = desktop_file_name(&spec.device_id, &spec.package).ok_or_else(invalid)?;
    spec.icon = None;
    if let (Some(src), Some(dest)) = (
        icon_source.filter(|p| p.is_file()),
        icon_path(data, &spec.device_id, &spec.package),
    ) {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        // A missing icon is not worth failing the pin for.
        if fs::copy(src, &dest).is_ok() {
            spec.icon = Some(dest.to_string_lossy().into_owned());
        }
    }
    let content = desktop_entry(&spec).ok_or_else(invalid)?;
    let dir = applications_dir(data);
    fs::create_dir_all(&dir)?;
    let path = dir.join(file);
    fs::write(&path, content)?;
    Ok(path)
}

/// Remove the launcher entry and its icon copy. Missing files are fine.
pub fn unpin(data: &Path, device_id: &str, package: &str) -> io::Result<()> {
    let Some(file) = desktop_file_name(device_id, package) else {
        return Ok(());
    };
    let gone = |r: io::Result<()>| match r {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    gone(fs::remove_file(applications_dir(data).join(file)))?;
    if let Some(icon) = icon_path(data, device_id, package) {
        gone(fs::remove_file(icon))?;
    }
    Ok(())
}

/// Packages of this device that have a launcher entry.
pub fn pinned_packages(data: &Path, device_id: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(applications_dir(data)) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| package_from_file_name(&e.file_name().to_string_lossy(), device_id))
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: &str = "5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915";

    fn spec() -> PinSpec {
        PinSpec {
            label: "Firefox".into(),
            phone_name: "Galaxy S24".into(),
            device_id: DEVICE.into(),
            package: "org.mozilla.firefox".into(),
            exec: vec!["tether".into()],
            icon: Some("/home/u/.local/share/icons/hicolor/128x128/apps/tether-5b7ad2d1-org.mozilla.firefox.png".into()),
        }
    }

    #[test]
    fn names() {
        assert_eq!(device8(DEVICE), "5b7ad2d1");
        assert_eq!(device8("AB-cd"), "abcd");
        assert_eq!(
            entry_id(DEVICE, "org.mozilla.firefox").as_deref(),
            Some("tether-5b7ad2d1-org.mozilla.firefox")
        );
        assert_eq!(
            desktop_file_name(DEVICE, "org.mozilla.firefox").as_deref(),
            Some("tether-5b7ad2d1-org.mozilla.firefox.desktop")
        );
        assert_eq!(entry_id(DEVICE, "../evil"), None);
        assert_eq!(entry_id("", "org.x"), None);
        assert_eq!(
            package_from_file_name("tether-5b7ad2d1-org.mozilla.firefox.desktop", DEVICE)
                .as_deref(),
            Some("org.mozilla.firefox")
        );
        // Another device's entry, another program's file, a broken name.
        assert_eq!(
            package_from_file_name("tether-ad75ecdd-org.mozilla.firefox.desktop", DEVICE),
            None
        );
        assert_eq!(package_from_file_name("firefox.desktop", DEVICE), None);
        assert_eq!(
            package_from_file_name("tether-5b7ad2d1-.desktop", DEVICE),
            None
        );
    }

    #[test]
    fn entry_content() {
        let text = desktop_entry(&spec()).unwrap();
        let expected = "\
[Desktop Entry]
Type=Application
Version=1.5
Name=Firefox
Comment=On Galaxy S24
Exec=tether --app 5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915 org.mozilla.firefox
Icon=/home/u/.local/share/icons/hicolor/128x128/apps/tether-5b7ad2d1-org.mozilla.firefox.png
Terminal=false
Categories=Utility;
Keywords=phone;android;tether;
StartupNotify=true
StartupWMClass=tether-5b7ad2d1-org.mozilla.firefox
X-Tether-Device=5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915
X-Tether-Package=org.mozilla.firefox
";
        assert_eq!(text, expected);
    }

    #[test]
    fn hostile_labels_cannot_add_keys_or_commands() {
        let mut s = spec();
        s.label = "Evil\nExec=rm -rf ~\r\n\\x".into();
        s.phone_name = "Phone\n[Desktop Action x]".into();
        s.icon = None;
        let text = desktop_entry(&s).unwrap();
        assert!(text.contains("Name=Evil\\nExec=rm -rf ~\\n\\\\x\n"));
        assert!(text.contains("Comment=On Phone\\n[Desktop Action x]\n"));
        assert_eq!(text.matches("\nExec=").count(), 1);
        assert_eq!(text.lines().filter(|l| l.starts_with('[')).count(), 1);
        assert!(text.contains("Icon=org.tether.Tether\n"));
        // An empty label falls back to the package; an empty phone name too.
        s.label = "  ".into();
        s.phone_name.clear();
        let text = desktop_entry(&s).unwrap();
        assert!(text.contains("Name=org.mozilla.firefox\n"));
        assert!(text.contains("Comment=On your phone\n"));
    }

    #[test]
    fn invalid_input_gives_no_entry() {
        let mut s = spec();
        s.package = "org.x; rm -rf /".into();
        assert_eq!(desktop_entry(&s), None);
        let mut s = spec();
        s.device_id = "abc def".into();
        assert_eq!(desktop_entry(&s), None);
        let mut s = spec();
        s.exec.clear();
        assert_eq!(desktop_entry(&s), None);
    }

    #[test]
    fn exec_quoting() {
        let mut s = spec();
        s.exec = vec!["/home/me/my builds/te$t %x/tether".into(), "--mock".into()];
        assert_eq!(
            exec_line(&s),
            format!(
                "\"/home/me/my builds/te\\\\$t %%x/tether\" --mock --app {DEVICE} org.mozilla.firefox"
            )
        );
        assert_eq!(quote_exec_arg("a\"b`c\\d"), "\"a\\\"b\\`c\\\\d\"");
        assert_eq!(quote_exec_arg(""), "\"\"");
        assert_eq!(quote_exec_arg("/usr/bin/tether"), "/usr/bin/tether");
    }

    #[test]
    fn exec_command_choice() {
        let program = |exe: Option<&str>| launcher_program(None, exe.map(Path::new));
        assert_eq!(exec_command(program(None), false), ["tether"]);
        assert_eq!(
            exec_command(program(Some("/usr/bin/tether")), false),
            ["tether"]
        );
        assert_eq!(program(Some("/app/bin/tether")), "tether");
        assert_eq!(
            exec_command(program(Some("/src/target/debug/tether")), true),
            ["/src/target/debug/tether", "--mock"]
        );
    }

    #[test]
    fn launcher_from_the_environment_replaces_the_running_binary() {
        // Inside an AppImage the binary is under a mount that goes away.
        let exe = Path::new("/tmp/.mount_TetherAbCdEf/usr/bin/tether");
        assert_eq!(
            launcher_program(Some("/home/u/Apps/Tetheron.AppImage"), Some(exe)),
            "/home/u/Apps/Tetheron.AppImage"
        );
        // Unset or empty: as before.
        assert_eq!(launcher_program(None, Some(exe)), exe.to_str().unwrap());
        assert_eq!(launcher_program(Some(""), Some(exe)), exe.to_str().unwrap());
        assert_eq!(launcher_program(Some(""), None), "tether");
    }

    #[test]
    fn exec_value_quotes_the_launcher_path() {
        assert_eq!(
            exec_value("tether", &["--background"]),
            "tether --background"
        );
        assert_eq!(
            exec_value("/home/u/My Apps/Tetheron 100%.AppImage", &["--background"]),
            "\"/home/u/My Apps/Tetheron 100%%.AppImage\" --background"
        );
        // A backslash is quoted for Exec and then escaped as a string value.
        assert_eq!(exec_value("/a\\b c", &[]), "\"/a\\\\\\\\b c\"");
        // The same path in a pinned app's entry.
        let spec = PinSpec {
            label: "Maps".into(),
            phone_name: "Phone".into(),
            device_id: "ab".repeat(32),
            package: "com.example.maps".into(),
            exec: exec_command(
                launcher_program(Some("/home/u/My Apps/Tetheron.AppImage"), None),
                false,
            ),
            icon: None,
        };
        assert!(exec_line(&spec).starts_with("\"/home/u/My Apps/Tetheron.AppImage\" --app "));
    }

    #[test]
    fn pin_and_unpin_on_disk() {
        let data = std::env::temp_dir().join(format!("tether-pin-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&data);
        fs::create_dir_all(&data).unwrap();
        let icon_src = data.join("source.png");
        fs::write(&icon_src, b"png").unwrap();

        assert!(pinned_packages(&data, DEVICE).is_empty());
        let path = pin(&data, spec(), Some(&icon_src)).unwrap();
        assert!(path.ends_with("applications/tether-5b7ad2d1-org.mozilla.firefox.desktop"));
        let text = fs::read_to_string(&path).unwrap();
        let icon = icon_path(&data, DEVICE, "org.mozilla.firefox").unwrap();
        assert!(icon.is_file());
        assert!(text.contains(&format!("Icon={}\n", icon.display())));

        // A second app without an icon, and an entry of another device.
        let mut other = spec();
        other.package = "com.android.settings".into();
        pin(&data, other, None).unwrap();
        fs::write(data.join("applications/tether-ad75ecdd-org.x.desktop"), "x").unwrap();
        assert_eq!(
            pinned_packages(&data, DEVICE),
            ["com.android.settings", "org.mozilla.firefox"]
        );

        unpin(&data, DEVICE, "org.mozilla.firefox").unwrap();
        assert!(!path.exists());
        assert!(!icon.exists());
        assert_eq!(pinned_packages(&data, DEVICE), ["com.android.settings"]);
        // Unpinning what is not pinned is fine.
        unpin(&data, DEVICE, "org.mozilla.firefox").unwrap();
        unpin(&data, DEVICE, "../../etc/passwd").unwrap();
        // Refused before anything is written.
        let mut bad = spec();
        bad.package = "a b".into();
        assert!(pin(&data, bad, None).is_err());
        let _ = fs::remove_dir_all(&data);
    }
}
