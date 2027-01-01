// SPDX-License-Identifier: GPL-3.0-or-later
//! Which Linux distribution this is, and what the packages Tetheron may ask
//! the user to install are called there.
//!
//! The daemon and the app name a package when something optional is missing
//! (a GStreamer plug-in, the virtual camera's kernel module). Package names
//! differ between the Debian family, Fedora, Arch Linux and openSUSE, so
//! the hints are built here. The same names are in
//! `packaging/tarball/install.sh` and `docs/reference/supported-platforms.md`.
//! Change them together.

use std::sync::OnceLock;

use tether_i18n::{gettext, gettext_f};

/// A group of distributions that share package names and a package manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    /// Debian, Ubuntu, Linux Mint and their derivatives (`apt`).
    Debian,
    /// Fedora and its relatives (`dnf`).
    Fedora,
    /// Arch Linux and its derivatives (`pacman`).
    Arch,
    /// openSUSE and its derivatives (`zypper`).
    Suse,
    /// Anything else: hints describe the component instead of naming a package.
    Other,
}

/// Something a hint asks the user to install.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Component {
    /// GStreamer base plug-ins (`appsrc`, `opusdec`, `videoconvert`).
    GstBase,
    /// GStreamer good plug-ins (`v4l2sink`).
    GstGood,
    /// GStreamer bad plug-ins (`h264parse`).
    GstBad,
    /// A software H.264 decoder for GStreamer.
    H264Decoder,
}

/// The family of the running system, read once from `/etc/os-release`
/// (`/usr/lib/os-release` when that is missing).
pub fn family() -> Family {
    static FAMILY: OnceLock<Family> = OnceLock::new();
    *FAMILY.get_or_init(|| {
        ["/etc/os-release", "/usr/lib/os-release"]
            .iter()
            .find_map(|path| std::fs::read_to_string(path).ok())
            .map(|text| Family::from_os_release(&text))
            .unwrap_or(Family::Other)
    })
}

impl Family {
    /// The family an `os-release` file describes: `ID` decides, then the
    /// entries of `ID_LIKE` in their order.
    pub fn from_os_release(text: &str) -> Family {
        let value = |key: &str| {
            text.lines().find_map(|line| {
                let (k, v) = line.split_once('=')?;
                (k.trim() == key).then(|| v.trim().trim_matches(['"', '\'']).to_ascii_lowercase())
            })
        };
        let id = value("ID").unwrap_or_default();
        let like = value("ID_LIKE").unwrap_or_default();
        std::iter::once(id.as_str())
            .chain(like.split_whitespace())
            .find_map(|id| match id {
                "debian" | "ubuntu" | "linuxmint" => Some(Family::Debian),
                "fedora" | "rhel" | "centos" => Some(Family::Fedora),
                "arch" | "archlinux" | "manjaro" | "endeavouros" | "cachyos" => Some(Family::Arch),
                "opensuse" | "opensuse-tumbleweed" | "opensuse-leap" | "suse" => Some(Family::Suse),
                _ => None,
            })
            .unwrap_or(Family::Other)
    }

    /// The package that holds `component`, or `None` on an unknown
    /// distribution.
    pub fn package(self, component: Component) -> Option<&'static str> {
        use Component::*;
        Some(match (self, component) {
            (Family::Debian, GstBase) => "gstreamer1.0-plugins-base",
            (Family::Debian, GstGood) => "gstreamer1.0-plugins-good",
            (Family::Debian, GstBad) => "gstreamer1.0-plugins-bad",
            (Family::Debian, H264Decoder) => "gstreamer1.0-libav",
            (Family::Fedora, GstBase) => "gstreamer1-plugins-base",
            (Family::Fedora, GstGood) => "gstreamer1-plugins-good",
            (Family::Fedora, GstBad) => "gstreamer1-plugins-bad-free",
            (Family::Fedora, H264Decoder) => "gstreamer1-plugin-openh264",
            (Family::Arch, GstBase) => "gst-plugins-base",
            (Family::Arch, GstGood) => "gst-plugins-good",
            (Family::Arch, GstBad) => "gst-plugins-bad",
            (Family::Arch, H264Decoder) => "gst-libav",
            (Family::Suse, GstBase) => "gstreamer-plugins-base",
            (Family::Suse, GstGood) => "gstreamer-plugins-good",
            (Family::Suse, GstBad) => "gstreamer-plugins-bad",
            // The OpenH264 plug-in comes with the parser in gstreamer-plugins-bad.
            (Family::Suse, H264Decoder) => "libopenh264-8",
            (Family::Other, _) => return None,
        })
    }

    /// What to install for `component`, to follow the word "install": a
    /// package name here, a description on an unknown distribution.
    pub fn what_to_install(self, component: Component) -> String {
        if let Some(package) = self.package(component) {
            return package.to_owned();
        }
        // Translators: the four texts that follow stand in the place of a
        // package name after the word "install", as in "(install the
        // GStreamer base plug-ins)".
        match component {
            Component::GstBase => gettext("the GStreamer base plug-ins"),
            Component::GstGood => gettext("the GStreamer good plug-ins"),
            Component::GstBad => gettext("the GStreamer bad plug-ins"),
            Component::H264Decoder => gettext("an H.264 decoder for GStreamer"),
        }
    }

    /// A sentence for the user interface: `Install the package “…”.`
    pub fn install_sentence(self, component: Component) -> String {
        match (self.package(component), component) {
            // Translators: {package} is the name of a software package.
            (Some(package), _) => {
                gettext_f("Install the package “{package}”.", &[("package", &package)])
            }
            (None, Component::GstBase) => gettext("Install the GStreamer base plug-ins."),
            (None, Component::GstGood) => gettext("Install the GStreamer good plug-ins."),
            (None, Component::GstBad) => gettext("Install the GStreamer bad plug-ins."),
            (None, Component::H264Decoder) => gettext("Install an H.264 decoder for GStreamer."),
        }
    }

    /// The terminal command that installs the `v4l2loopback` kernel module
    /// for the virtual camera, or `None` on an unknown distribution.
    pub fn v4l2loopback_command(self) -> Option<&'static str> {
        match self {
            Family::Debian => Some("sudo apt install v4l2loopback-dkms v4l2loopback-utils"),
            Family::Fedora => Some("sudo dnf install akmod-v4l2loopback"),
            Family::Arch => {
                Some("sudo pacman -S --needed v4l2loopback-dkms v4l2loopback-utils linux-headers")
            }
            Family::Suse => Some("sudo zypper install v4l2loopback-kmp-default v4l2loopback-utils"),
            Family::Other => None,
        }
    }

    /// What the user has to know beyond [`Self::v4l2loopback_command`], as
    /// a sentence, or an empty string.
    pub fn v4l2loopback_note(self) -> String {
        match self {
            Family::Fedora => gettext("The package comes from the RPM Fusion Free repository."),
            Family::Arch => gettext(
                "For another kernel than “linux”, name its headers package in place of \
                 “linux-headers”.",
            ),
            Family::Debian | Family::Suse | Family::Other => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_from_os_release() {
        let cases = [
            ("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n", Family::Debian),
            (
                "NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n",
                Family::Debian,
            ),
            ("ID=debian\n", Family::Debian),
            ("ID=pop\nID_LIKE=\"ubuntu debian\"\n", Family::Debian),
            (
                "NAME=\"Fedora Linux\"\nID=fedora\nVERSION_ID=41\n",
                Family::Fedora,
            ),
            (
                "ID=\"nobara\"\nID_LIKE=\"rhel centos fedora\"\n",
                Family::Fedora,
            ),
            ("ID=arch\n", Family::Arch),
            ("ID=manjaro\nID_LIKE=arch\n", Family::Arch),
            ("ID=endeavouros\nID_LIKE='arch'\n", Family::Arch),
            (
                "ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n",
                Family::Suse,
            ),
            ("ID=opensuse-tumbleweed\n", Family::Suse),
            ("ID=opensuse-leap\n", Family::Suse),
            ("ID=derivative\nID_LIKE='opensuse suse'\n", Family::Suse),
            ("ID=derivative\nID_LIKE=suse\n", Family::Suse),
            ("ID=arch\nID_LIKE=suse\n", Family::Arch),
            ("ID=nixos\n", Family::Other),
            ("", Family::Other),
        ];
        for (text, family) in cases {
            assert_eq!(Family::from_os_release(text), family, "{text:?}");
        }
        // VERSION_ID and friends are not mistaken for ID.
        assert_eq!(
            Family::from_os_release("VERSION_ID=fedora\nID=arch\n"),
            Family::Arch
        );
    }

    #[test]
    fn every_known_family_names_every_package() {
        use Component::*;
        for family in [Family::Debian, Family::Fedora, Family::Arch, Family::Suse] {
            for component in [GstBase, GstGood, GstBad, H264Decoder] {
                let package = family.package(component).expect("package");
                assert_eq!(family.what_to_install(component), package);
                assert_eq!(
                    family.install_sentence(component),
                    format!("Install the package “{package}”.")
                );
            }
            assert!(family.v4l2loopback_command().unwrap().starts_with("sudo "));
        }
        assert_eq!(
            Family::Debian.package(GstBad),
            Some("gstreamer1.0-plugins-bad")
        );
        assert_eq!(
            Family::Fedora.package(H264Decoder),
            Some("gstreamer1-plugin-openh264")
        );
        assert_eq!(Family::Arch.package(GstGood), Some("gst-plugins-good"));
    }

    #[test]
    fn tumbleweed_packages() {
        use Component::*;
        let family = Family::Suse;
        assert_eq!(family.package(GstBase), Some("gstreamer-plugins-base"));
        assert_eq!(family.package(GstGood), Some("gstreamer-plugins-good"));
        assert_eq!(family.package(GstBad), Some("gstreamer-plugins-bad"));
        assert_eq!(family.package(H264Decoder), Some("libopenh264-8"));
        assert_eq!(
            family.v4l2loopback_command(),
            Some("sudo zypper install v4l2loopback-kmp-default v4l2loopback-utils")
        );
    }

    #[test]
    fn unknown_distribution_gets_a_description() {
        assert_eq!(Family::Other.package(Component::GstBad), None);
        assert_eq!(
            Family::Other.install_sentence(Component::H264Decoder),
            "Install an H.264 decoder for GStreamer."
        );
        assert_eq!(Family::Other.v4l2loopback_command(), None);
        assert_eq!(Family::Other.v4l2loopback_note(), "");
    }

    #[test]
    fn running_system_is_detected_without_panicking() {
        let _ = family();
    }
}
