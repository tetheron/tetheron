// SPDX-License-Identifier: GPL-3.0-or-later
//! Phone apps on the desktop (Milestone 4.2): what the launcher
//! (`widgets/apps_view.rs`) and the app windows (`mirror/window.rs`) share.
//!
//! * [`pin`]: "Pin to desktop" launcher entries.
//! * [`AppLaunch`]: `tether --app <device> <package>` from the command line.

pub mod pin;

use crate::i18n::{gettext, gettext_f};

/// `--app <device id or prefix> <package>` taken out of the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppLaunch {
    pub device: String,
    pub package: String,
}

/// Remove `--app <device> <package>` from `args` (GLib's option parser
/// cannot take two values for one option). `Err` carries a usage message.
pub fn take_app_launch(args: &mut Vec<String>) -> Result<Option<AppLaunch>, String> {
    let Some(pos) = args.iter().position(|a| a == "--app") else {
        return Ok(None);
    };
    // Translators: printed in the terminal; "tether --app" is the command
    // and stays as it is, the words in <…> name its two values.
    let usage = gettext("usage: tether --app <device id> <package>");
    let value = |i: usize| -> Option<String> {
        args.get(i)
            .filter(|v| !v.is_empty() && !v.starts_with('-'))
            .cloned()
    };
    let (Some(device), Some(package)) = (value(pos + 1), value(pos + 2)) else {
        return Err(usage);
    };
    if !crate::backend::apps::valid_package(&package) {
        // Translators: printed in the terminal; {package} is what the user
        // typed where the package name of a phone app belongs.
        let mut message = gettext_f(
            "“{package}” is not an app's package name",
            &[("package", &package)],
        );
        message.push('\n');
        message.push_str(&usage);
        return Err(message);
    }
    args.drain(pos..pos + 3);
    Ok(Some(AppLaunch { device, package }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn app_launch_is_taken_out_of_the_arguments() {
        let mut a = args(&[
            "tether",
            "--mock",
            "--app",
            "5b7a",
            "org.mozilla.firefox",
            "-b",
        ]);
        let launch = take_app_launch(&mut a).unwrap().unwrap();
        assert_eq!(launch.device, "5b7a");
        assert_eq!(launch.package, "org.mozilla.firefox");
        assert_eq!(a, ["tether", "--mock", "-b"]);

        let mut a = args(&["tether", "--background"]);
        assert_eq!(take_app_launch(&mut a), Ok(None));
        assert_eq!(a.len(), 2);
    }

    #[test]
    fn app_launch_needs_two_plain_values() {
        for bad in [
            &["tether", "--app"][..],
            &["tether", "--app", "5b7a"],
            &["tether", "--app", "5b7a", "--mock"],
            &["tether", "--app", "--mock", "org.x"],
            &["tether", "--app", "5b7a", "not a package"],
            &["tether", "--app", "5b7a", ""],
        ] {
            let mut a = args(bad);
            assert!(take_app_launch(&mut a).is_err(), "{bad:?}");
        }
    }
}
