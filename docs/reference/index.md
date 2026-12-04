# Reference

Reference pages describe Tether as it is: commands, settings, files,
permissions, interfaces. They are checked against the code. To learn Tether,
start with the [tutorials](../tutorials/index.md); to reach a goal, use the
[how-to guides](../how-to/index.md).

Entries marked **0.5.0** on these pages are not part of the latest release
(0.4.1).

## For users

- [Features and Phone Link parity](feature-parity.md): every feature of
  Microsoft Phone Link, whether Tether has it, in which tier and since which
  release.
- [Supported platforms](supported-platforms.md): distributions, session
  types, package dependencies, Android versions, and what has been tested.
- [Command-line tools](cli.md): every subcommand of `tether-cli`, the options
  of `tether` and `tetherd`, and the environment variables they read.
- [Configuration and files](configuration.md): every setting, every file and
  directory, the systemd unit, the D-Bus service, network ports and the
  firewall profile.
- [Android permissions and grants](android-permissions.md): every permission
  of the Android app, the special accesses and the grants over adb.
- [Glossary](glossary.md): the terms this documentation uses.
- [Changelog](changelog.md): what changed in each release.

## For developers

- [D-Bus API](dbus-api.md): the interfaces `org.tether.Daemon1` and
  `org.tether.Device1` that the daemon offers to the app, to `tether-cli`
  and to your own programs.
- [Wire protocol](protocol.md): transport, discovery, pairing and the
  messages between phone and desktop, including the shell helper protocol.
