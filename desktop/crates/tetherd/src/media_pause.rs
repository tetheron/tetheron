// SPDX-License-Identifier: GPL-3.0-or-later
//! Pause the desktop's MPRIS players while a call rings or is in progress
//! and resume the ones that were playing when it ends (docs/reference/dbus-api.md
//! "Daemon behaviour during calls"). Tether's own players
//! (`org.mpris.MediaPlayer2.tether_*`) are never touched.

use tracing::{debug, info};
use zbus::Connection;

/// Prefix of every MPRIS bus name.
pub const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
/// Prefix of the players this daemon exports for phones.
pub const OWN_PREFIX: &str = "org.mpris.MediaPlayer2.tether_";

/// Pure bookkeeping: which players we paused.
#[derive(Debug, Default)]
pub struct PauseBook {
    paused: Vec<String>,
    active: bool,
}

impl PauseBook {
    /// Whether a pause is in effect.
    pub fn active(&self) -> bool {
        self.active
    }

    /// Start pausing: given `(bus name, PlaybackStatus)` of every player,
    /// return the players to pause now (playing, not ours, not already
    /// paused by us). Calling it again while active picks up players that
    /// started playing in the meantime.
    pub fn begin(&mut self, players: &[(String, String)]) -> Vec<String> {
        self.active = true;
        let mut out = Vec::new();
        for (name, status) in players {
            if !name.starts_with(MPRIS_PREFIX) || name.starts_with(OWN_PREFIX) {
                continue;
            }
            if status == "Playing" && !self.paused.contains(name) {
                self.paused.push(name.clone());
                out.push(name.clone());
            }
        }
        out
    }

    /// Stop pausing: the players to resume, given their current status
    /// (a player the user resumed or stopped during the call is left alone).
    pub fn end(&mut self, players: &[(String, String)]) -> Vec<String> {
        self.active = false;
        let paused = std::mem::take(&mut self.paused);
        paused
            .into_iter()
            .filter(|name| players.iter().any(|(n, s)| n == name && s == "Paused"))
            .collect()
    }
}

#[zbus::proxy(
    interface = "org.mpris.MediaPlayer2.Player",
    default_path = "/org/mpris/MediaPlayer2",
    gen_blocking = false
)]
trait Player {
    fn pause(&self) -> zbus::Result<()>;
    fn play(&self) -> zbus::Result<()>;
    #[zbus(property)]
    fn playback_status(&self) -> zbus::Result<String>;
}

/// `(bus name, PlaybackStatus)` of every MPRIS player on the session bus
/// except ours.
pub async fn list_players(conn: &Connection) -> Vec<(String, String)> {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else {
        return Vec::new();
    };
    let names = dbus.list_names().await.unwrap_or_default();
    let mut out = Vec::new();
    for name in names {
        let name = name.as_str().to_string();
        if !name.starts_with(MPRIS_PREFIX) || name.starts_with(OWN_PREFIX) {
            continue;
        }
        let status = match player(conn, &name).await {
            Some(p) => p.playback_status().await.unwrap_or_default(),
            None => String::new(),
        };
        out.push((name, status));
    }
    out
}

async fn player(conn: &Connection, name: &str) -> Option<PlayerProxy<'static>> {
    PlayerProxy::builder(conn)
        .destination(name.to_string())
        .ok()?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .ok()
}

/// Pause `names`.
pub async fn pause(conn: &Connection, names: &[String]) {
    for n in names {
        if let Some(p) = player(conn, n).await {
            match p.pause().await {
                Ok(()) => info!("paused {n} for a call"),
                Err(e) => debug!("pause {n}: {e}"),
            }
        }
    }
}

/// Resume `names`.
pub async fn resume(conn: &Connection, names: &[String]) {
    for n in names {
        if let Some(p) = player(conn, n).await {
            match p.play().await {
                Ok(()) => info!("resumed {n} after the call"),
                Err(e) => debug!("resume {n}: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: &str, s: &str) -> (String, String) {
        (format!("{MPRIS_PREFIX}{n}"), s.to_string())
    }

    #[test]
    fn pauses_only_playing_foreign_players() {
        let mut b = PauseBook::default();
        let players = vec![
            p("spotify", "Playing"),
            p("vlc", "Paused"),
            p("tether_7ffe27ee", "Playing"),
            ("org.example.Other".into(), "Playing".into()),
        ];
        assert_eq!(b.begin(&players), vec![p("spotify", "").0]);
        assert!(b.active());
        // Called again while ringing → active: nothing new to pause.
        assert!(b.begin(&players).is_empty());
        // A player that starts during the call is paused too.
        let mut later = players.clone();
        later.push(p("firefox.instance1", "Playing"));
        assert_eq!(b.begin(&later), vec![p("firefox.instance1", "").0]);
    }

    #[test]
    fn resumes_only_what_we_paused_and_is_still_paused() {
        let mut b = PauseBook::default();
        b.begin(&[
            p("spotify", "Playing"),
            p("mpv", "Playing"),
            p("vlc", "Paused"),
        ]);
        // During the call the user stopped mpv; vlc was never ours.
        let now = vec![
            p("spotify", "Paused"),
            p("mpv", "Stopped"),
            p("vlc", "Paused"),
        ];
        assert_eq!(b.end(&now), vec![p("spotify", "").0]);
        assert!(!b.active());
        // A second end is a no-op.
        assert!(b.end(&now).is_empty());
    }

    #[test]
    fn vanished_player_is_not_resumed() {
        let mut b = PauseBook::default();
        b.begin(&[p("spotify", "Playing")]);
        assert!(b.end(&[]).is_empty());
    }
}
