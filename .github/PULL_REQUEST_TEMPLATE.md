<!-- Thank you. The contributor guide explains each line of this checklist:
     https://tetheron.github.io/tetheron/contributing/pull-requests.html -->

## What and why

<!-- What changes, and what problem it solves. Link the issue ("Closes #123")
     and the ADR if the behaviour follows from one. -->

## How it was tested

<!-- Commands you ran, phone model / Android version and desktop / session if
     you tested on hardware. Screenshots for user interface changes, taken
     with the mock backend or with demonstration data only. -->

## Checklist

- [ ] Commits are signed off (`git commit -s`) and follow Conventional Commits
- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`
      and `cargo test --workspace` pass (desktop changes)
- [ ] `./gradlew :app:testDebugUnitTest :app:assembleDebug` passes (Android changes)
- [ ] Protocol changes update `proto/`, Rust, Kotlin and
      `docs/reference/protocol.md` together
- [ ] Documentation describes the new behaviour; `CHANGELOG.md` has a line
      under "Unreleased" for anything a user would notice
- [ ] Nothing in this change comes from reverse engineering proprietary
      software; reused open-source code is credited in `NOTICE`
