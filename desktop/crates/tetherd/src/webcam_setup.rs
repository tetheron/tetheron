// SPDX-License-Identifier: GPL-3.0-or-later
//! The machine side of the webcam (ADR-0019): is `v4l2loopback` installed
//! and loaded, is there a device for us, and running the packaged set-up
//! script through `pkexec`.
//!
//! Everything is read from sysfs, procfs and `/lib/modules` below a root
//! directory ([`Probe`]), so the decisions are tested against a fake tree.
//! No device node is opened here.

use std::path::{Path, PathBuf};

use tether_i18n::{gettext, gettext_f};

use crate::webcam::CARD_LABEL;

/// The packaged set-up script (polkit action `org.tether.webcam-setup`).
pub const SCRIPT: &str = "/usr/libexec/tether/tether-webcam-setup";
/// Environment override of [`SCRIPT`] (running from a build tree).
pub const SCRIPT_ENV: &str = "TETHER_WEBCAM_SETUP";
/// Actions the script knows.
pub const ACTIONS: [&str; 3] = ["load", "persist", "remove"];
/// Shown when the module is missing (the apps show the install command).
pub fn install_hint() -> String {
    gettext("The virtual camera driver (v4l2loopback) is not installed")
}

const SECURE_BOOT_VAR: &str =
    "sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c";
const MODPROBE_CONF: &str = "etc/modprobe.d/tether-webcam.conf";
const MODULES_LOAD_CONF: &str = "etc/modules-load.d/tether-webcam.conf";
/// Enabled instead of the two files where another program's file sets the
/// module's options.
const BOOT_UNIT_LINK: &str = "etc/systemd/system/multi-user.target.wants/tether-webcam.service";

/// `WebcamSetupState`, `WebcamSetupDetail`, `WebcamDevice`, `WebcamPersistent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// `unsupported`, `not_installed`, `not_loaded`, `no_device`, `ready`.
    pub state: &'static str,
    /// Reason or next step.
    pub detail: String,
    /// Device node, empty unless `ready`.
    pub device: String,
    /// The load-at-boot files exist.
    pub persistent: bool,
}

/// Where the machine's state is read from (`/` outside tests).
#[derive(Clone, Debug)]
pub struct Probe {
    root: PathBuf,
}

impl Default for Probe {
    fn default() -> Self {
        Self::new("/")
    }
}

impl Probe {
    /// Read below `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// `uname -r`.
    pub fn kernel_release(&self) -> Option<String> {
        std::fs::read_to_string(self.path("proc/sys/kernel/osrelease"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !s.contains('/'))
    }

    /// Whether the running kernel has a `v4l2loopback` module (what
    /// `modinfo v4l2loopback` answers).
    pub fn module_installed(&self) -> bool {
        let Some(release) = self.kernel_release() else {
            return false;
        };
        let dir = format!("lib/modules/{release}");
        let in_dep = std::fs::read_to_string(self.path(&format!("{dir}/modules.dep")))
            .map(|dep| {
                dep.lines().any(|l| {
                    l.split(':')
                        .next()
                        .and_then(|p| p.rsplit('/').next())
                        .is_some_and(|f| f.starts_with("v4l2loopback.ko"))
                })
            })
            .unwrap_or(false);
        // DKMS and manual installs, in case depmod has not run yet.
        in_dep
            || [
                "updates/dkms",
                "updates",
                "extra",
                "kernel/drivers/media/v4l2-core",
            ]
            .iter()
            .any(|sub| {
                std::fs::read_dir(self.path(&format!("{dir}/{sub}")))
                    .map(|entries| {
                        entries.flatten().any(|e| {
                            e.file_name()
                                .to_string_lossy()
                                .starts_with("v4l2loopback.ko")
                        })
                    })
                    .unwrap_or(false)
            })
    }

    /// Whether the package's sources are there although no module was built
    /// for the running kernel (a failed DKMS build).
    pub fn module_source_present(&self) -> bool {
        std::fs::read_dir(self.path("usr/src"))
            .map(|entries| {
                entries
                    .flatten()
                    .any(|e| e.file_name().to_string_lossy().starts_with("v4l2loopback-"))
            })
            .unwrap_or(false)
    }

    /// Whether the module is loaded.
    pub fn module_loaded(&self) -> bool {
        self.path("sys/module/v4l2loopback").is_dir()
    }

    /// Virtual video devices as `(number, card label)`, ascending.
    pub fn virtual_devices(&self) -> Vec<(u32, String)> {
        let mut out: Vec<(u32, String)> =
            std::fs::read_dir(self.path("sys/devices/virtual/video4linux"))
                .map(|entries| {
                    entries
                        .flatten()
                        .filter_map(|e| {
                            let nr: u32 = e
                                .file_name()
                                .to_string_lossy()
                                .strip_prefix("video")?
                                .parse()
                                .ok()?;
                            let name = std::fs::read_to_string(e.path().join("name")).ok()?;
                            Some((nr, name.trim().to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default();
        out.sort();
        out
    }

    /// Secure Boot on (`Some(true)`), off, or unknown (no EFI variables).
    pub fn secure_boot(&self) -> Option<bool> {
        // Four attribute bytes, then the value.
        let data = std::fs::read(self.path(SECURE_BOOT_VAR)).ok()?;
        data.get(4).map(|b| *b == 1)
    }

    /// Whether `persist` has set up the device for every boot: both
    /// load-at-boot files exist, or the boot unit is enabled.
    pub fn persistent(&self) -> bool {
        (self.path(MODPROBE_CONF).is_file() && self.path(MODULES_LOAD_CONF).is_file())
            || self.path(BOOT_UNIT_LINK).symlink_metadata().is_ok()
    }
}

/// `/dev/video<N>` as a number.
fn device_number(path: &str) -> Option<u32> {
    path.trim().strip_prefix("/dev/video")?.parse().ok()
}

/// The machine's webcam set-up state. `sink` is whether this build can
/// feed a V4L2 device at all, `configured` the `webcam_device` key and
/// `last_error` what the last failed set-up run said.
pub fn detect(
    probe: &Probe,
    sink: &Result<(), String>,
    configured: &str,
    last_error: &str,
) -> Status {
    let status = |state: &'static str, detail: String, device: String| Status {
        state,
        detail,
        device,
        persistent: probe.persistent(),
    };
    if let Err(why) = sink {
        return status("unsupported", why.clone(), String::new());
    }
    let configured = configured.trim();
    if probe.module_loaded() {
        let devices = probe.virtual_devices();
        // Only ever a virtual device: a real camera is never written to.
        let found = if configured.is_empty() {
            devices.iter().find(|(_, name)| name == CARD_LABEL)
        } else {
            device_number(configured).and_then(|nr| devices.iter().find(|(n, _)| *n == nr))
        };
        if let Some((nr, _)) = found {
            return status("ready", String::new(), format!("/dev/video{nr}"));
        }
        let detail = if !last_error.is_empty() {
            last_error.to_string()
        } else if !configured.is_empty() {
            let value = format!("{configured:?}");
            // Translators: webcam_device is a key of the configuration file, {value} what it is set to.
            gettext_f(
                "webcam_device {value} is not a v4l2loopback device",
                &[("value", &value)],
            )
        } else if devices.is_empty() {
            // Translators: v4l2loopback is the kernel module of the virtual camera, {name} the name its device should have.
            gettext_f(
                "v4l2loopback is loaded without a device named \"{name}\"",
                &[("name", &CARD_LABEL)],
            )
        } else {
            let devices = devices
                .iter()
                .map(|(nr, name)| format!("/dev/video{nr} \"{name}\""))
                .collect::<Vec<_>>()
                .join(", ");
            // Translators: {name} is the name the device should have, {devices} a list of the devices that exist; webcam_device is a key of the configuration file.
            gettext_f(
                "v4l2loopback is loaded without a device named \"{name}\" (it has {devices}); \
                 set webcam_device to use one of them",
                &[("name", &CARD_LABEL), ("devices", &devices)],
            )
        };
        return status("no_device", detail, String::new());
    }
    if probe.module_installed() {
        let detail = if !last_error.is_empty() {
            last_error.to_string()
        } else if probe.secure_boot() == Some(true) {
            gettext(
                "The virtual camera driver is installed but not loaded. Secure Boot is on: \
                 loading works only if the module was signed with an enrolled key",
            )
        } else {
            gettext("The virtual camera driver is installed but not loaded")
        };
        return status("not_loaded", detail, String::new());
    }
    let detail = match (probe.module_source_present(), probe.kernel_release()) {
        // Translators: {release} is the version of the running kernel; keep the command as it is.
        (true, Some(release)) => gettext_f(
            "v4l2loopback is installed but was not built for the running kernel {release} \
             (try: sudo dkms autoinstall)",
            &[("release", &release)],
        ),
        _ => install_hint(),
    };
    status("not_installed", detail, String::new())
}

/// Turn the script's last line into something a user can act on.
pub fn explain(line: &str) -> String {
    let line = line.trim().trim_start_matches("error:").trim();
    if line.contains("Key was rejected by service") {
        // Translators: keep the command as it is.
        return gettext(
            "Secure Boot rejected the virtual camera driver: its signing key is not \
             enrolled. Enrol the machine owner key (sudo mokutil --import \
             /var/lib/shim-signed/mok/MOK.der, then reboot and confirm) and try again",
        );
    }
    if line.contains("Operation not permitted") || line.contains("Lockdown") {
        // Translators: {error} is the kernel's message.
        return gettext_f(
            "The kernel refused to load the virtual camera driver ({error})",
            &[("error", &line)],
        );
    }
    if line.is_empty() {
        return gettext("The set-up script failed");
    }
    line.to_string()
}

/// The script to run: the override, else the packaged one.
pub fn script_path() -> PathBuf {
    std::env::var_os(SCRIPT_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(SCRIPT))
}

/// Whether this process runs with `NoNewPrivileges` (the packaged systemd
/// unit sets it): a setuid `pkexec` started from here could not become root.
pub fn no_new_privs() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .map(|s| no_new_privs_in(&s))
        .unwrap_or(false)
}

fn no_new_privs_in(status: &str) -> bool {
    status
        .lines()
        .find_map(|l| l.strip_prefix("NoNewPrivs:"))
        .is_some_and(|v| v.trim() == "1")
}

/// The command that runs the script as root: `pkexec`, started through a
/// transient unit of the user's service manager when this process itself
/// may not gain privileges.
pub fn launcher(no_new_privs: bool) -> Vec<String> {
    let mut cmd: Vec<String> = Vec::new();
    if no_new_privs {
        cmd.extend(
            [
                "systemd-run",
                "--user",
                "--quiet",
                "--wait",
                "--pipe",
                "--collect",
                "--",
            ]
            .map(String::from),
        );
    }
    cmd.push("pkexec".into());
    cmd
}

/// Run `<launcher…> <script> <action>` and wait for it. `Err` carries
/// `cancelled` when the polkit prompt was dismissed, else the script's
/// last line.
pub async fn run_setup(launcher: &[String], script: &Path, action: &str) -> Result<String, String> {
    let Some((program, first_args)) = launcher.split_first() else {
        return Err("no launcher".to_string());
    };
    if !ACTIONS.contains(&action) {
        return Err(format!("unknown action {action:?}"));
    }
    if !script.is_file() {
        // The AppImage cannot install the root-owned helper by itself.
        if let Some(appimage) = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
            let path = Path::new(&appimage).display();
            // Translators: {path} is the path of the AppImage file; keep the command as it is.
            return Err(gettext_f(
                "The webcam set-up is not installed. Run this once in a terminal: sudo {path} --install-system",
                &[("path", &path)],
            ));
        }
        let path = script.display();
        return Err(gettext_f(
            "The set-up script {path} is not installed. It comes with the Tetheron package, version 0.5.0 or newer; install or update the package and try again.",
            &[("path", &path)],
        ));
    }
    let out = tokio::process::Command::new(program)
        .args(first_args)
        .arg(script)
        .arg(action)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| match e.kind() {
            // Translators: {program} is the name of a command (pkexec, systemd-run).
            std::io::ErrorKind::NotFound => {
                gettext_f("{program} is not installed", &[("program", &program)])
            }
            _ => format!("cannot run {program}: {e}"),
        })?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let last = text
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or_default()
        .chars()
        .take(300)
        .collect::<String>();
    match out.status.code() {
        Some(0) => Ok(last),
        // pkexec: 126 = the user dismissed the prompt, 127 = not authorised.
        Some(126) => Err("cancelled".to_string()),
        Some(127) if last.is_empty() || last.contains("Not authorized") => {
            Err(gettext("Not authorised to set up the virtual camera"))
        }
        _ => Err(explain(&last)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A fake root with the running kernel's release.
    fn tree() -> (tempfile::TempDir, Probe) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("proc/sys/kernel")).unwrap();
        fs::write(root.join("proc/sys/kernel/osrelease"), "6.17.0-1032-oem\n").unwrap();
        fs::create_dir_all(root.join("lib/modules/6.17.0-1032-oem")).unwrap();
        fs::write(
            root.join("lib/modules/6.17.0-1032-oem/modules.dep"),
            "kernel/drivers/media/common/videobuf2/videobuf2-v4l2.ko.zst: kernel/x.ko.zst\n",
        )
        .unwrap();
        let probe = Probe::new(root);
        (dir, probe)
    }

    fn install(root: &Path) {
        let dep = root.join("lib/modules/6.17.0-1032-oem/modules.dep");
        let mut text = fs::read_to_string(&dep).unwrap();
        text.push_str(
            "updates/dkms/v4l2loopback.ko.zst: kernel/drivers/media/v4l2-core/videodev.ko.zst\n",
        );
        fs::write(dep, text).unwrap();
    }

    fn load(root: &Path) {
        fs::create_dir_all(root.join("sys/module/v4l2loopback")).unwrap();
    }

    fn device(root: &Path, nr: u32, label: &str) {
        let dir = root.join(format!("sys/devices/virtual/video4linux/video{nr}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("name"), format!("{label}\n")).unwrap();
    }

    fn secure_boot(root: &Path, on: bool) {
        let var = root.join(SECURE_BOOT_VAR);
        fs::create_dir_all(var.parent().unwrap()).unwrap();
        fs::write(var, [6, 0, 0, 0, u8::from(on)]).unwrap();
    }

    const OK: Result<(), String> = Ok(());

    #[test]
    fn states_from_a_fake_tree() {
        let (dir, probe) = tree();
        let root = dir.path();

        // Nothing there.
        let s = detect(&probe, &OK, "", "");
        assert_eq!(s.state, "not_installed");
        assert_eq!(s.detail, install_hint());
        assert!(s.device.is_empty() && !s.persistent);
        assert_eq!(probe.secure_boot(), None);

        // Sources without a module for this kernel: DKMS did not build it.
        fs::create_dir_all(root.join("usr/src/v4l2loopback-0.12.7")).unwrap();
        let s = detect(&probe, &OK, "", "");
        assert_eq!(s.state, "not_installed");
        assert!(s.detail.contains("6.17.0-1032-oem") && s.detail.contains("dkms"));

        // Built for another kernel only: still not installed.
        fs::create_dir_all(root.join("lib/modules/6.8.0-generic/updates/dkms")).unwrap();
        fs::write(
            root.join("lib/modules/6.8.0-generic/updates/dkms/v4l2loopback.ko.zst"),
            "",
        )
        .unwrap();
        assert!(!probe.module_installed());

        // Installed, not loaded.
        install(root);
        assert!(probe.module_installed());
        let s = detect(&probe, &OK, "", "");
        assert_eq!(s.state, "not_loaded");
        assert!(!s.detail.contains("Secure Boot"));
        secure_boot(root, false);
        assert_eq!(probe.secure_boot(), Some(false));
        assert!(!detect(&probe, &OK, "", "").detail.contains("Secure Boot"));
        secure_boot(root, true);
        assert!(detect(&probe, &OK, "", "").detail.contains("Secure Boot"));
        // The last set-up error wins over the generic text.
        let s = detect(&probe, &OK, "", "Secure Boot rejected the driver");
        assert_eq!(
            (s.state, s.detail.as_str()),
            ("not_loaded", "Secure Boot rejected the driver")
        );

        // Loaded by someone else: no device of ours.
        load(root);
        let s = detect(&probe, &OK, "", "");
        assert_eq!(s.state, "no_device");
        device(root, 10, "OBS Virtual Camera");
        let s = detect(&probe, &OK, "", "");
        assert_eq!(s.state, "no_device");
        assert!(
            s.detail.contains("/dev/video10 \"OBS Virtual Camera\""),
            "{}",
            s.detail
        );
        // ... unless webcam_device names a loopback device.
        let s = detect(&probe, &OK, "/dev/video10", "");
        assert_eq!((s.state, s.device.as_str()), ("ready", "/dev/video10"));
        // A device that is not virtual (a real camera) is never accepted.
        let s = detect(&probe, &OK, "/dev/video0", "");
        assert_eq!(s.state, "no_device");
        assert!(s.detail.contains("/dev/video0"));
        assert_eq!(detect(&probe, &OK, "video10", "").state, "no_device");

        // Our device.
        device(root, 42, CARD_LABEL);
        let s = detect(&probe, &OK, "", "an older error");
        assert_eq!((s.state, s.device.as_str()), ("ready", "/dev/video42"));
        assert!(s.detail.is_empty());
        assert_eq!(
            probe.virtual_devices(),
            vec![
                (10, "OBS Virtual Camera".to_string()),
                (42, CARD_LABEL.to_string())
            ]
        );

        // Load-at-boot files: both are needed.
        fs::create_dir_all(root.join("etc/modprobe.d")).unwrap();
        fs::create_dir_all(root.join("etc/modules-load.d")).unwrap();
        fs::write(root.join(MODPROBE_CONF), "options v4l2loopback\n").unwrap();
        assert!(!detect(&probe, &OK, "", "").persistent);
        fs::write(root.join(MODULES_LOAD_CONF), "v4l2loopback\n").unwrap();
        assert!(detect(&probe, &OK, "", "").persistent);

        // Or the boot unit, where another program owns the module options.
        fs::remove_file(root.join(MODPROBE_CONF)).unwrap();
        assert!(!detect(&probe, &OK, "", "").persistent);
        let link = root.join(BOOT_UNIT_LINK);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/etc/systemd/system/tether-webcam.service", &link).unwrap();
        assert!(detect(&probe, &OK, "", "").persistent);

        // A build without the feature (or without v4l2sink) says so first.
        let s = detect(&probe, &Err("no v4l2sink".into()), "", "");
        assert_eq!((s.state, s.detail.as_str()), ("unsupported", "no v4l2sink"));
        assert!(s.device.is_empty() && s.persistent);
    }

    #[test]
    fn a_module_found_only_on_disk_counts_as_installed() {
        let (dir, probe) = tree();
        let dkms = dir.path().join("lib/modules/6.17.0-1032-oem/updates/dkms");
        fs::create_dir_all(&dkms).unwrap();
        assert!(!probe.module_installed());
        fs::write(dkms.join("v4l2loopback.ko"), "").unwrap();
        assert!(probe.module_installed());
        // No release, no answer.
        fs::remove_file(dir.path().join("proc/sys/kernel/osrelease")).unwrap();
        assert!(!probe.module_installed());
    }

    #[test]
    fn script_errors_are_explained() {
        assert!(explain(
            "modprobe: ERROR: could not insert 'v4l2loopback': Key was rejected by service"
        )
        .contains("Secure Boot"));
        assert!(explain(
            "modprobe: ERROR: could not insert 'v4l2loopback': Operation not permitted"
        )
        .contains("refused"));
        assert_eq!(
            explain("error: no free device number"),
            "no free device number"
        );
        assert_eq!(explain("  "), "The set-up script failed");
        assert_eq!(device_number("/dev/video42"), Some(42));
        assert_eq!(device_number("/dev/video"), None);
        assert_eq!(device_number("/dev/sda"), None);
    }

    #[tokio::test]
    async fn the_script_runs_through_the_launcher() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("setup");
        // Stands in for the script: `sh <script> <action>`.
        fs::write(
            &script,
            "case \"$1\" in\n\
             load) echo working; echo 'ok: /dev/video42';;\n\
             persist) echo \"modprobe: ERROR: could not insert 'v4l2loopback': Key was rejected by service\" >&2; exit 1;;\n\
             remove) exit 126;;\n\
             esac\n",
        )
        .unwrap();
        let sh = &["/bin/sh".to_string()][..];
        assert_eq!(
            run_setup(sh, &script, "load").await,
            Ok("ok: /dev/video42".to_string())
        );
        let e = run_setup(sh, &script, "persist").await.unwrap_err();
        assert!(e.contains("Secure Boot"), "{e}");
        assert_eq!(
            run_setup(sh, &script, "remove").await,
            Err("cancelled".to_string())
        );
        // Only the fixed actions; nothing is run for anything else.
        assert!(run_setup(sh, &script, "load; rm -rf /").await.is_err());
        assert!(run_setup(sh, &script, "").await.is_err());
        // Missing pieces.
        let e = run_setup(sh, &dir.path().join("nope"), "load")
            .await
            .unwrap_err();
        assert!(e.contains("not installed"), "{e}");
        let e = run_setup(&["/nonexistent/pkexec".to_string()], &script, "load")
            .await
            .unwrap_err();
        assert!(e.contains("not installed"), "{e}");
        assert!(run_setup(&[], &script, "load").await.is_err());
        // With arguments in front of the script, as for `systemd-run … pkexec`.
        assert_eq!(
            run_setup(&["/usr/bin/env".into(), "sh".into()], &script, "load").await,
            Ok("ok: /dev/video42".to_string())
        );
    }

    #[test]
    fn pkexec_goes_through_the_service_manager_under_no_new_privileges() {
        assert_eq!(launcher(false), ["pkexec"]);
        let l = launcher(true);
        assert_eq!(l[0], "systemd-run");
        assert!(l.contains(&"--user".to_string()) && l.contains(&"--wait".to_string()));
        assert_eq!(l.last().unwrap(), "pkexec");
        assert!(no_new_privs_in(
            "Name:\ttetherd\nNoNewPrivs:\t1\nSeccomp:\t0\n"
        ));
        assert!(!no_new_privs_in("Name:\ttetherd\nNoNewPrivs:\t0\n"));
        assert!(!no_new_privs_in(""));
    }
}
