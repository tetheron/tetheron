# Contributing to Tether

Thanks for helping build a Phone Link for Linux. Code, testing on phones and
distributions we do not own, bug reports and documentation are all welcome.

This file is the short version. The full contributor guide is part of the
documentation, under [`docs/contributing/`](docs/contributing/index.md).

## Ground rules

- **Clean room.** Do not decompile, disassemble, sniff or otherwise analyse
  Microsoft Phone Link / Link to Windows binaries or traffic, and do not
  contribute knowledge obtained that way. Public documentation, screenshots
  and user-visible behaviour are fine. Open-source code may be reused only
  under GPL-3.0-compatible licences and must be credited.
- **Licence and DCO.** All contributions are GPL-3.0-or-later. Sign off every
  commit (`git commit -s`) to certify the
  [Developer Certificate of Origin](https://developercertificate.org/). There
  is no CLA.
- **Conduct.** Reviews talk about code, not people. The
  [code of conduct](CODE_OF_CONDUCT.md) applies everywhere the project meets.
- **Privacy.** A test phone is often someone's daily phone. Never put real
  messages, contacts, numbers, photos or device identifiers into issues, logs,
  tests or screenshots.

## Where to start

| You want to | Read |
|---|---|
| Build Tether and try it without a phone | [Tutorial: build and run Tether without a phone](docs/contributing/first-build.md) |
| Set up the Rust and Android toolchains | [Set up a development environment](docs/contributing/development-environment.md) |
| Run your build in place of the installed one | [Build, run and install from source](docs/contributing/build-and-run.md) |
| Run the tests, and test against a real phone safely | [Test your changes](docs/contributing/testing.md) |
| Find out why something does not work | [Debug Tether](docs/contributing/debugging.md) |
| Add a message, a capability or a D-Bus method | [Add or change a protocol feature](docs/contributing/change-the-protocol.md) |
| Find your way around the code | [Repository layout](docs/contributing/repository-layout.md) |
| Know the conventions | [Code style](docs/contributing/code-style.md) |
| Improve these pages | [Write documentation](docs/contributing/writing-documentation.md) |
| Understand why things are the way they are | [Architecture](docs/explanation/architecture.md), the [decision records](docs/adr/README.md) and the [roadmap](docs/roadmap.md) |

## Pull requests in brief

The details, including commit message format and the decision record process,
are in [Submit a pull request](docs/contributing/pull-requests.md).

1. Open or pick an issue and say that you are working on it.
2. Branch from `main`. Keep the pull request to one feature or fix. A protocol
   change touches `proto/`, Rust and Kotlin in the same pull request.
3. Make the checks pass that CI runs:

   ```sh
   # desktop/ (CI builds with RUSTFLAGS="-D warnings")
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace

   # android/
   ./gradlew :app:testDebugUnitTest :app:assembleDebug

   # repository root, when docs/ changed
   python3 docs/tools/check_links.py && mdbook build
   ```

4. Write [Conventional Commits](https://www.conventionalcommits.org/)
   (`feat(android): …`, `fix(tetherd): …`), signed off.
5. Update the documentation and `CHANGELOG.md` for anything a user would
   notice.
6. Anything expensive to reverse (protocol shape, cryptography, a platform
   mechanism, packaging, licence) needs an
   [architecture decision record](docs/adr/README.md).

## Reporting bugs and security issues

Use the [issue templates](https://github.com/Manas-salian/tether/issues/new/choose)
and follow [Report a bug](docs/how-to/report-a-bug.md) for what to include.
Security issues go through the private process in [`SECURITY.md`](SECURITY.md),
not the public tracker.
