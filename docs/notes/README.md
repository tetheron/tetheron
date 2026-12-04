# Engineering notes

These are working notes written while Tether was being built: research
reports, spikes and session records. They are kept because the decisions in
the [architecture decision records](../adr/README.md) cite them, and because
they record measurements and dead ends that are expensive to rediscover.

They are a record, not a guide. Each note describes what was known on the day
it was written and is not updated afterwards; where a note and the rest of this
documentation disagree, the [reference](../reference/index.md) and the code are
right.

| Note | What it records |
|---|---|
| [Call audio spike (2026-11-15)](2026-11-15-call-audio-spike.md) | Why call audio did not reach the PC, how PipeWire exposes a phone's hands-free link, and the echo cancellation set-up that worked |
| [Milestone 4 session notes (2026-11-15)](2026-11-15-m4-session-notes.md) | What was and was not verified on a real phone for the enhanced tier, and the privacy rules for device tests |
| [Milestone 4 research: desktop](m4-research-desktop.md) | adb integration, video decoding and presentation, audio and virtual camera options on Linux |
| [Milestone 4 research: shell helper](m4-research-shell-helper.md) | What a process running as `shell` can do on Android: displays, input, audio, camera, clipboard |
