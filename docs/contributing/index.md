# Contributing to Tether

Tether is a clean-room Phone Link for Linux: a Kotlin and Compose app for
Android (`android/`), a Rust workspace for the desktop (`desktop/`: the daemon
`tetherd`, the GTK app `tether`, `tether-cli`) and the protobuf schemas both
sides share (`proto/`). This guide is for people who want to change any of
them, test them or document them.

## Ways to help

- **Test on your phone and distribution.** Tether is developed against a
  small number of devices. A report that says "this works" or "this does not
  work" on another phone model, Android skin, distribution or desktop session
  is a real contribution. The
  [supported platforms](../reference/supported-platforms.md) page shows what
  has been checked; the [verification checklists](testing.md) give you steps
  to follow.
- **Report bugs.** Follow [Report a bug](../how-to/report-a-bug.md). Report
  security problems privately, as described in
  [`SECURITY.md`](https://github.com/Manas-salian/tether/blob/main/SECURITY.md),
  not in the public tracker.
- **Write code.** Fix a bug, finish an open item from the
  [roadmap](../roadmap.md), or pick an issue. Say in the issue that you are
  working on it.
- **Improve the documentation.** Corrections, missing steps and unclear
  sentences are all welcome. See [Write documentation](writing-documentation.md).
- **Translations.** Not yet. The text of both apps is in English in the
  source code, and neither app has a translation catalogue. Adding one is a
  code contribution to discuss in an issue first.

## Where to start

1. Work through the [tutorial](first-build.md). It takes you from a fresh
   clone to a running daemon paired with a fake phone. You do not need an
   Android phone or the Android toolchain for it.
2. Read the [architecture](../explanation/architecture.md) page for the
   overall shape, and the [repository layout](repository-layout.md) to find
   your way around the source.
3. Before you open a pull request, read
   [Submit a pull request](pull-requests.md).

## How this guide is organised

| Page | What it is for |
|---|---|
| [Tutorial: build and run Tether without a phone](first-build.md) | A first exercise: build, test, run the app against a fake daemon and the daemon against a fake phone |
| [Set up a development environment](development-environment.md) | Install the Linux and Android toolchains and prepare a test phone |
| [Build, run and install from source](build-and-run.md) | Build each part, run debug builds in place of or beside the installed ones, build the APK and the `.deb` |
| [Test your changes](testing.md) | Unit tests, what CI runs, the fake backends, the manual checklists and the rules for tests on a real phone |
| [Debug Tether](debugging.md) | Logs on both sides, D-Bus inspection, call audio, the enhanced tier and the mirror window |
| [Add or change a protocol feature](change-the-protocol.md) | Change `proto/`, the Rust side and the Kotlin side together |
| [Submit a pull request](pull-requests.md) | Branches, commit messages, sign-off and review |
| [Write documentation](writing-documentation.md) | Page kinds, language and Markdown conventions of this site |
| [Package and release](release-process.md) | Version numbers, tags, the `.deb` and the signed APK |
| [Repository layout](repository-layout.md) | What lives in which directory and crate |
| [Code style](code-style.md) | Rules for Rust, Kotlin, protobuf and shell |
| [Platform findings](platform-findings.md) | Behaviour of Android, vendor skins and Linux desktops that the code depends on |

## Ground rules

- **Clean room.** Do not analyse Microsoft Phone Link or Link to Windows
  binaries or traffic, and do not contribute knowledge obtained that way. See
  [Clean room, licence and distribution](../explanation/clean-room.md).
- **GPL-3.0-or-later with DCO sign-off.** Every commit carries a
  `Signed-off-by` line (`git commit -s`). There is no contributor licence
  agreement. See [Submit a pull request](pull-requests.md).
- **Be kind, be specific.** Reviews talk about code, not people. The
  [code of conduct](https://github.com/Manas-salian/tether/blob/main/CODE_OF_CONDUCT.md)
  applies everywhere in the project.

## How decisions are made

Anything that is expensive to reverse is recorded as an architecture decision
record (ADR): the shape of the protocol, cryptography, a platform mechanism, a
dependency on a system service, the packaging format, the licence. The
[list of ADRs](../adr/README.md) answers most "why not X" questions. If you
think an answer is wrong, the way to change it is a new ADR that supersedes
the old one, proposed in a pull request.

Small implementation choices do not need an ADR. A comment in the code or a
line in the pull request is enough.

The [roadmap](../roadmap.md) records what each milestone contains, what has
shipped and what is still unverified. A pull request that completes a feature
updates the roadmap and the
[feature parity](../reference/feature-parity.md) table.
