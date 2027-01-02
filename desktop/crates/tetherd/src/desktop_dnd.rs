// SPDX-License-Identifier: GPL-3.0-or-later
//! The desktop's own do-not-disturb switch: which desktop has one we know,
//! and how to read, set and watch it. Used by the DND sync
//! (`features::dnd_sync`).
//!
//! | Desktop  | Where the switch is |
//! |----------|---------------------|
//! | GNOME    | GSettings `org.gnome.desktop.notifications` `show-banners` (false = on) |
//! | Cinnamon | GSettings `org.cinnamon.desktop.notifications` `display-notifications` (false = on) |
//! | Plasma   | `org.freedesktop.Notifications`: property `Inhibited`, methods `Inhibit` / `UnInhibit` |
//! | Xfce     | Xfconf channel `xfce4-notifyd`, property `/do-not-disturb` |
//!
//! GSettings is reached through the `gsettings` program, so that the daemon
//! needs no GLib.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, bail, Context};
use futures::StreamExt;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedSender;
use zbus::{Connection, OwnedVariant, Variant};

/// Longest we wait for `gsettings` or for a D-Bus answer.
const TIMEOUT: Duration = Duration::from_secs(5);

/// What `Inhibit` is told about us (Plasma shows it in its notification
/// settings while the inhibition lasts).
const INHIBIT_APP: &str = crate::notify::DESKTOP_ENTRY;

const XFCE_CHANNEL: &str = "xfce4-notifyd";
const XFCE_PROPERTY: &str = "/do-not-disturb";

/// A desktop whose do-not-disturb switch we can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desktop {
    /// GNOME Shell.
    Gnome,
    /// Cinnamon.
    Cinnamon,
    /// KDE Plasma.
    Plasma,
    /// Xfce with xfce4-notifyd.
    Xfce,
}

impl Desktop {
    /// Name on D-Bus (`DndSyncDesktop`) and in logs.
    pub fn as_str(self) -> &'static str {
        match self {
            Desktop::Gnome => "gnome",
            Desktop::Cinnamon => "cinnamon",
            Desktop::Plasma => "plasma",
            Desktop::Xfce => "xfce",
        }
    }

    /// Bus name that tells the desktop is running. The daemon can start
    /// before the desktop and does not always inherit `XDG_CURRENT_DESKTOP`,
    /// so the session bus is asked, not the environment.
    fn bus_name(self) -> &'static str {
        match self {
            Desktop::Gnome => "org.gnome.Shell",
            Desktop::Cinnamon => "org.Cinnamon",
            Desktop::Plasma => "org.kde.plasmashell",
            Desktop::Xfce => "org.xfce.SessionManager",
        }
    }

    /// GSettings schema and key of the switch; the key is true while
    /// notifications are *shown*.
    fn gsettings_key(self) -> Option<(&'static str, &'static str)> {
        match self {
            Desktop::Gnome => Some(("org.gnome.desktop.notifications", "show-banners")),
            Desktop::Cinnamon => Some((
                "org.cinnamon.desktop.notifications",
                "display-notifications",
            )),
            Desktop::Plasma | Desktop::Xfce => None,
        }
    }
}

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait PlasmaNotifications {
    #[zbus(property)]
    fn inhibited(&self) -> zbus::Result<bool>;

    fn inhibit(
        &self,
        desktop_entry: &str,
        reason: &str,
        hints: HashMap<&str, Variant<'_>>,
    ) -> zbus::Result<u32>;

    #[zbus(name = "UnInhibit")]
    fn uninhibit(&self, cookie: u32) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.xfce.Xfconf",
    default_service = "org.xfce.Xfconf",
    default_path = "/org/xfce/Xfconf"
)]
trait Xfconf {
    #[zbus(name = "GetProperty")]
    fn read(&self, channel: &str, property: &str) -> zbus::Result<OwnedVariant>;

    #[zbus(name = "SetProperty")]
    fn write(&self, channel: &str, property: &str, value: Variant<'_>) -> zbus::Result<()>;

    #[zbus(name = "PropertyExists")]
    fn exists(&self, channel: &str, property: &str) -> zbus::Result<bool>;

    #[zbus(signal, name = "PropertyChanged")]
    fn changed(&self, channel: String, property: String, value: OwnedVariant) -> zbus::Result<()>;
}

async fn capped<T, E>(f: impl std::future::Future<Output = Result<T, E>>) -> anyhow::Result<T>
where
    E: Into<anyhow::Error>,
{
    tokio::time::timeout(TIMEOUT, f)
        .await
        .map_err(|_| anyhow!("no answer in {} s", TIMEOUT.as_secs()))?
        .map_err(Into::into)
}

/// Runs `gsettings` with `args` and returns what it printed.
async fn gsettings(args: &[&str]) -> anyhow::Result<String> {
    let out = capped(
        Command::new("gsettings")
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("gsettings")?;
    if !out.status.success() {
        bail!("gsettings {} failed ({})", args.join(" "), out.status);
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A GSettings boolean as printed by `gsettings get` or, after the key name,
/// by `gsettings monitor`.
fn parse_gsettings_bool(text: &str) -> Option<bool> {
    match text.rsplit(':').next()?.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// The desktop's do-not-disturb switch.
pub struct DesktopDnd {
    conn: Connection,
    /// Plasma: the inhibition we hold, if any.
    cookie: Mutex<Option<u32>>,
}

impl DesktopDnd {
    /// `conn` is the session bus.
    pub fn new(conn: Connection) -> Self {
        Self {
            conn,
            cookie: Mutex::new(None),
        }
    }

    fn cookie(&self) -> std::sync::MutexGuard<'_, Option<u32>> {
        self.cookie.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The running desktop, if it is one we know and its switch is there.
    pub async fn detect(&self) -> Option<Desktop> {
        let dbus = zbus::fdo::DBusProxy::new(&self.conn).await.ok()?;
        for desktop in [
            Desktop::Cinnamon,
            Desktop::Gnome,
            Desktop::Plasma,
            Desktop::Xfce,
        ] {
            let Ok(name) = zbus::names::BusName::try_from(desktop.bus_name()) else {
                continue;
            };
            if !capped(dbus.name_has_owner(name)).await.unwrap_or(false) {
                continue;
            }
            // The bus name says which desktop; a read says whether the
            // switch exists in this version of it.
            return self.get(desktop).await.is_ok().then_some(desktop);
        }
        None
    }

    /// Whether do not disturb is on.
    pub async fn get(&self, desktop: Desktop) -> anyhow::Result<bool> {
        if let Some((schema, key)) = desktop.gsettings_key() {
            let text = gsettings(&["get", schema, key]).await?;
            let shown = parse_gsettings_bool(&text)
                .ok_or_else(|| anyhow!("{schema} {key} is {text:?}, not a boolean"))?;
            return Ok(!shown);
        }
        match desktop {
            Desktop::Plasma => {
                let proxy = capped(PlasmaNotificationsProxy::new(&self.conn)).await?;
                capped(proxy.inhibited()).await
            }
            _ => {
                let proxy = capped(XfconfProxy::new(&self.conn)).await?;
                // Unset until the user first touches the switch: off.
                if !capped(proxy.exists(XFCE_CHANNEL, XFCE_PROPERTY)).await? {
                    return Ok(false);
                }
                let value = capped(proxy.read(XFCE_CHANNEL, XFCE_PROPERTY)).await?;
                bool::try_from(value).map_err(|e| anyhow!("{XFCE_PROPERTY}: {e}"))
            }
        }
    }

    /// Turns do not disturb on or off.
    pub async fn set(&self, desktop: Desktop, on: bool) -> anyhow::Result<()> {
        if let Some((schema, key)) = desktop.gsettings_key() {
            let shown = if on { "false" } else { "true" };
            gsettings(&["set", schema, key, shown]).await?;
            return Ok(());
        }
        match desktop {
            Desktop::Plasma => {
                let proxy = capped(PlasmaNotificationsProxy::new(&self.conn)).await?;
                let held = *self.cookie();
                match (on, held) {
                    (true, Some(_)) => {}
                    (true, None) => {
                        let reason = tether_i18n::gettext("The phone is in do not disturb");
                        let cookie =
                            capped(proxy.inhibit(INHIBIT_APP, &reason, HashMap::new())).await?;
                        *self.cookie() = Some(cookie);
                    }
                    (false, Some(cookie)) => {
                        capped(proxy.uninhibit(cookie)).await?;
                        *self.cookie() = None;
                    }
                    // Plasma has no call that ends a do not disturb the user
                    // started in Plasma itself.
                    (false, None) => bail!("do not disturb was turned on in Plasma itself"),
                }
                Ok(())
            }
            _ => {
                let proxy = capped(XfconfProxy::new(&self.conn)).await?;
                capped(proxy.write(XFCE_CHANNEL, XFCE_PROPERTY, Variant::from(on))).await
            }
        }
    }

    /// Sends the current state, then every change, to `tx`. Returns when the
    /// watch breaks (the desktop went away, `gsettings` ended) or `tx` closed.
    pub async fn watch(&self, desktop: Desktop, tx: UnboundedSender<bool>) -> anyhow::Result<()> {
        if let Some((schema, key)) = desktop.gsettings_key() {
            // Start the monitor first, so that no change between the read and
            // the monitor is lost.
            let mut child = Command::new("gsettings")
                .args(["monitor", schema, key])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .context("gsettings monitor")?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| anyhow!("gsettings monitor has no output"))?;
            if tx.send(self.get(desktop).await?).is_err() {
                return Ok(());
            }
            let mut lines = BufReader::new(stdout).lines();
            while let Some(line) = lines.next_line().await? {
                let Some(shown) = parse_gsettings_bool(&line) else {
                    continue;
                };
                if tx.send(!shown).is_err() {
                    return Ok(());
                }
            }
            bail!("gsettings monitor ended");
        }
        match desktop {
            Desktop::Plasma => {
                let proxy = capped(PlasmaNotificationsProxy::new(&self.conn)).await?;
                let mut changes = proxy.receive_inhibited_changed().await;
                let mut owner = proxy.0.receive_owner_changed().await?;
                if tx.send(capped(proxy.inhibited()).await?).is_err() {
                    return Ok(());
                }
                loop {
                    tokio::select! {
                        change = changes.next() => {
                            let Some(change) = change else { bail!("Plasma's notifications went away") };
                            if let Ok(on) = change.get().await {
                                if tx.send(on).is_err() {
                                    return Ok(());
                                }
                            }
                        }
                        name = owner.next() => {
                            // A new notification server does not know our
                            // inhibition; forget it and start again.
                            if !matches!(name, Some(Some(_))) || self.cookie().take().is_some() {
                                bail!("Plasma's notifications restarted");
                            }
                        }
                    }
                }
            }
            _ => {
                let proxy = capped(XfconfProxy::new(&self.conn)).await?;
                let mut changes = proxy.receive_changed().await?;
                if tx.send(self.get(desktop).await?).is_err() {
                    return Ok(());
                }
                while let Some(signal) = changes.next().await {
                    let Ok(args) = signal.args() else { continue };
                    if args.channel != XFCE_CHANNEL || args.property != XFCE_PROPERTY {
                        continue;
                    }
                    let Ok(on) = bool::try_from(args.value) else {
                        continue;
                    };
                    if tx.send(on).is_err() {
                        return Ok(());
                    }
                }
                bail!("Xfconf went away");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gsettings_booleans_are_read_from_get_and_monitor_lines() {
        assert_eq!(parse_gsettings_bool("true"), Some(true));
        assert_eq!(parse_gsettings_bool("false\n"), Some(false));
        assert_eq!(parse_gsettings_bool("show-banners: false"), Some(false));
        assert_eq!(
            parse_gsettings_bool("display-notifications: true"),
            Some(true)
        );
        assert_eq!(parse_gsettings_bool("uint32 5"), None);
        assert_eq!(parse_gsettings_bool(""), None);
    }

    #[test]
    fn gsettings_keys_are_true_while_notifications_are_shown() {
        assert_eq!(
            Desktop::Gnome.gsettings_key(),
            Some(("org.gnome.desktop.notifications", "show-banners"))
        );
        assert_eq!(
            Desktop::Cinnamon.gsettings_key(),
            Some((
                "org.cinnamon.desktop.notifications",
                "display-notifications"
            ))
        );
        assert_eq!(Desktop::Plasma.gsettings_key(), None);
        assert_eq!(Desktop::Xfce.gsettings_key(), None);
    }
}
