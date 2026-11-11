// SPDX-License-Identifier: GPL-3.0-or-later
//! Desktop ringtone for incoming calls: loops
//! `/usr/share/sounds/freedesktop/stereo/phone-incoming-call.oga` through
//! PipeWire with `pw-play` (or `paplay` via pipewire-pulse) until stopped.
//! Missing player or sound file: silently skipped.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use tracing::{debug, info};

/// The freedesktop sound theme's incoming-call sound.
pub const RINGTONE_FILE: &str = "/usr/share/sounds/freedesktop/stereo/phone-incoming-call.oga";
/// Players tried in order.
pub const PLAYERS: &[&str] = &["pw-play", "paplay"];
/// Pause between loops.
const GAP: Duration = Duration::from_millis(600);

/// First executable named `name` on `PATH`.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// The looping ringtone (idempotent start/stop).
#[derive(Default)]
pub struct Ringtone {
    running: Option<CancellationToken>,
    /// `(player, file)` override for tests.
    custom: Option<(PathBuf, PathBuf)>,
}

impl Ringtone {
    /// Whether it is playing.
    #[cfg(test)]
    pub fn is_playing(&self) -> bool {
        self.running.is_some()
    }

    /// Start or stop to match `on`.
    pub fn set(&mut self, on: bool) {
        if on {
            self.start();
        } else {
            self.stop();
        }
    }

    /// Start looping (no-op if already playing or nothing can play).
    pub fn start(&mut self) {
        if self.running.is_some() {
            return;
        }
        let (player, file) = match &self.custom {
            Some(c) => c.clone(),
            None => {
                if !Path::new(RINGTONE_FILE).exists() {
                    debug!("ringtone skipped: {RINGTONE_FILE} missing");
                    return;
                }
                let Some(player) = PLAYERS.iter().find_map(|p| which(p)) else {
                    debug!("ringtone skipped: neither pw-play nor paplay installed");
                    return;
                };
                (player, PathBuf::from(RINGTONE_FILE))
            }
        };
        info!("ringtone on ({})", player.display());
        let token = CancellationToken::new();
        self.running = Some(token.clone());
        tokio::spawn(async move {
            loop {
                let child = tokio::process::Command::new(&player)
                    .arg(&file)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true)
                    .spawn();
                let mut child = match child {
                    Ok(c) => c,
                    Err(e) => {
                        debug!("ringtone: {e}");
                        return;
                    }
                };
                tokio::select! {
                    _ = token.cancelled() => {
                        let _ = child.kill().await;
                        return;
                    }
                    r = child.wait() => {
                        if !r.map(|s| s.success()).unwrap_or(false) {
                            debug!("ringtone player failed; stopping");
                            return;
                        }
                    }
                }
                tokio::select! {
                    _ = token.cancelled() => return,
                    _ = tokio::time::sleep(GAP) => {}
                }
            }
        });
    }

    /// Stop (kills the player).
    pub fn stop(&mut self) {
        if let Some(t) = self.running.take() {
            info!("ringtone off");
            t.cancel();
        }
    }
}

impl Drop for Ringtone {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_finds_sh() {
        assert!(which("sh").is_some());
        assert!(which("definitely-not-a-binary-tether").is_none());
    }

    #[tokio::test]
    async fn start_stop_is_idempotent() {
        // `cat <file>` stands in for the player so the test makes no sound.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ring.oga");
        std::fs::write(&file, b"x").unwrap();
        let mut r = Ringtone {
            running: None,
            custom: Some((which("cat").unwrap(), file)),
        };
        r.stop();
        assert!(!r.is_playing());
        r.set(true);
        assert!(r.is_playing());
        r.set(true);
        tokio::time::sleep(Duration::from_millis(50)).await;
        r.set(false);
        assert!(!r.is_playing());
    }
}
