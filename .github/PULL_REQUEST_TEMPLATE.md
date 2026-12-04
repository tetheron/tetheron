<!-- Thank you. The contributor guide explains each line of this checklist:
     https://manas-salian.github.io/tether/contributing/pull-requests.html -->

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
- [ ] No knowledge from analysing Microsoft software or its traffic went into
      this change (clean room)
