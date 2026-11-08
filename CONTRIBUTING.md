# Contributing to Tether

Thanks for helping build a Phone Link for Linux. This file covers the mechanics;
the *why* behind the architecture is in [`docs/adr/`](docs/adr/README.md) and the
plan in [`docs/roadmap.md`](docs/roadmap.md). Read those first; most "why not X"
questions are answered there, and if the answer is wrong, the fix is a new ADR.

## Ground rules

- **Clean room.** Do not decompile, disassemble, sniff or otherwise analyse
  Microsoft Phone Link / Link to Windows binaries or traffic, and do not
  contribute knowledge obtained that way. Public documentation, screenshots and
  user-visible behaviour are fine. Open-source code may be reused only under
  GPL-3.0-compatible licences and must be credited.
- **Licence and DCO.** All contributions are GPL-3.0-or-later. Sign off every
  commit (`git commit -s`) to certify the
  [Developer Certificate of Origin](https://developercertificate.org/):
  `Signed-off-by: Your Name <you@example.com>`. We do not use a CLA.
- **Be kind, be specific.** Reviews talk about code, not people.

## Workflow

1. Open or pick an issue; say you are working on it.
2. Branch from `main`; keep PRs focused (one feature or fix). Protocol changes
   touch `proto/`, Rust and Kotlin in the same PR.
3. CI must be green: `cargo fmt --check`, `cargo clippy --workspace --all-targets
   -- -D warnings`, `cargo test --workspace`, `./gradlew :app:testDebugUnitTest
   :app:assembleDebug`.
4. Describe *what* and *why* in the PR; link the ADR if behaviour follows from
   one. Screenshots for UI.
5. One approving review from a maintainer, then squash-merge unless the history
   is meaningful.

### Commit messages

[Conventional Commits](https://www.conventionalcommits.org/):
`type(scope): summary` with types `feat`, `fix`, `docs`, `refactor`, `test`,
`build`, `ci`, `chore`, `perf`, and scopes such as `proto`, `core`, `tetherd`,
`gtk`, `cli`, `android`, `packaging`, `docs`. Breaking protocol changes add `!`
and a `BREAKING CHANGE:` footer. Example:

```
feat(android): forward RemoteInput replies for MessagingStyle notifications

Maps NotificationActionRequest.reply_text onto the action's RemoteInput and
fires the PendingIntent. Closes #42.

Signed-off-by: Jane Doe <jane@example.com>
```

## Architecture decision records

Anything expensive to reverse (protocol shape, crypto, platform mechanism,
dependency on a system service, packaging format, licence) gets an ADR:

1. Copy `docs/adr/0000-adr-template.md` to `docs/adr/NNNN-short-title.md` using
   the next free number.
2. Fill in Context (with the research), Decision, Consequences, Alternatives.
   Status `proposed`.
3. Open a PR; discussion happens there. Merge as `accepted` and add the row to
   `docs/adr/README.md` and, if it changes the plan, `docs/roadmap.md`.
4. Changing an accepted decision = new ADR that supersedes the old one; set the
   old one's status to `superseded by ADR-NNNN`. Never rewrite history.

Small implementation choices do not need an ADR; a comment or a line in the PR
is enough.

## Code style

### Rust (`desktop/`)

- `rustfmt` defaults (`cargo fmt --all`); `cargo clippy --workspace --all-targets
  -- -D warnings` must pass. Prefer fixing the lint to `#[allow]`; if you must
  allow, say why in a comment.
- MSRV is `rust-version` in `desktop/Cargo.toml`; no nightly features.
- Errors: `thiserror` in libraries, `anyhow` in binaries. No `unwrap()` outside
  tests except where a comment proves it cannot fail.
- Async: `tokio` everywhere; no blocking calls on the runtime (use
  `spawn_blocking` for file I/O bursts and crypto generation).
- Logging via `tracing`; never log message contents, keys, nonces or SAS values
  above `trace`.
- Every public item in `tether-core` has a doc comment. Protocol constants
  (ports, timeouts, limits) live in one place and match `docs/protocol.md`.
- Tests: unit tests next to the code, integration tests in `tests/`. Pairing
  and framing changes must keep the shared test vectors green.

### Kotlin (`android/`)

- Official Kotlin style (`kotlin.code.style=official`), ktlint-compatible
  formatting (4-space indent, trailing commas in multi-line declarations, no
  wildcard imports, 120-column soft limit). A `ktlint` Gradle task will be added;
  until then run `ktlint` locally if you have it.
- Compose: stateless composables with state hoisted to a `ViewModel`;
  `@Preview`s for screens; Material 3 only.
- Coroutines, not threads; structured concurrency; no `GlobalScope`.
- Manual dependency injection (constructor parameters, a small `AppGraph`).
  Do not add Hilt/Dagger without an ADR.
- No Google Play Services or Firebase dependencies, ever
  ([ADR-0008](docs/adr/0008-distribution.md)). Every new permission needs a
  one-line justification in the manifest comment and a mention in
  `docs/onboarding-android.md` if the user sees a prompt.
- Unit tests with JUnit; shared vectors from `docs/protocol.md`.

### Protobuf (`proto/`)

- Never reuse or renumber a field; reserve removed numbers. New messages go into
  the `Envelope` `oneof` in the next free block (see `envelope.proto` for the
  numbering scheme by feature). Document semantics in comments and in
  `docs/protocol.md`.

### Shell and packaging

- POSIX `sh`, `shellcheck`-clean, `set -eu`. Maintainer scripts must never fail
  the package install.

### Documentation

- Markdown, wrapped at about 80 columns, one sentence per idea. Tables for
  matrices. Keep `docs/feature-parity.md` and `docs/roadmap.md` in sync with
  what ships; every PR that completes a feature flips its status.

## Reporting bugs

Use the issue templates. Include phone model, Android version and OEM skin,
desktop distribution and session (X11/Wayland), `tether-cli log` output and the
phone's exported log, with anything personal removed. Security issues: see
[`SECURITY.md`](SECURITY.md), not the public tracker.
