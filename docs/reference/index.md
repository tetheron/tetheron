# Reference

Reference pages describe Tetheron as it is and are checked against the code.
Entries marked **0.5.0** ship with the next release. The latest release is
0.4.1.

## For users

- [Features and Phone Link parity](feature-parity.md): each feature, its
  tier and its status.
- [Supported platforms](supported-platforms.md): distributions, session
  types, package dependencies, Android versions, and what has been tested.
- [Command-line tools](cli.md): the subcommands of `tether-cli`, the options
  of `tether` and `tetherd`, and the environment variables they read.
- [Configuration and files](configuration.md): settings, files and
  directories, the systemd unit, the D-Bus service, network ports and the
  firewall profile.
- [Android permissions and grants](android-permissions.md): the permissions
  of the Android app, the special accesses and the grants over adb.
- [Glossary](glossary.md): the terms this documentation uses.
- [Changelog](changelog.md): what changed in each release.

## For developers

- [D-Bus API](dbus-api.md): the interfaces `org.tether.Daemon1` and
  `org.tether.Device1` of the daemon.
- [Wire protocol](protocol.md): transport, discovery, pairing and the
  messages between phone and desktop, including the shell helper protocol.
