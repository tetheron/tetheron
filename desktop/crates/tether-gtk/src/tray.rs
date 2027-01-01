// SPDX-License-Identifier: GPL-3.0-or-later
//! StatusNotifierItem tray icon via `ksni` (cargo feature `tray`).
//!
//! The tray object lives on the tokio runtime; the GTK side pushes state in
//! with [`TrayHandle::update`] and receives [`TrayCommand`]s over a channel.
//! Without a `StatusNotifierWatcher` on the bus (GNOME without the
//! AppIndicator extension) [`spawn`] fails and the caller degrades silently.

use ksni::menu::{MenuItem, StandardItem, SubMenu};
use ksni::{Icon, ToolTip, Tray, TrayMethods};
use tracing::debug;

use crate::config::APP_ID;
use crate::i18n::{gettext, gettext_f, ngettext_f};
use crate::util;

/// What the GTK side wants to know about a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayDevice {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub paired: bool,
    pub battery_level: i32,
    pub battery_charging: bool,
    /// Desktop-local unread message count.
    pub unread_messages: u32,
    pub can_send_files: bool,
    pub can_send_clipboard: bool,
    pub has_messages: bool,
    /// "Incoming call from Ada" / "On a call with Ada" / "" when idle.
    pub call_summary: String,
    /// A call is connected or being connected (offer "Return to call").
    pub in_call: bool,
    /// Unseen missed calls.
    pub missed_calls: u32,
    /// The device has a Calls tab.
    pub has_calls: bool,
}

/// Actions triggered from the tray menu / icon click.
#[derive(Debug, Clone)]
pub enum TrayCommand {
    Open,
    OpenDevice(String),
    OpenMessages(String),
    SendFiles(String),
    SendClipboard(String),
    OpenCall(String),
    OpenCalls(String),
    ShowQr,
    Quit,
}

pub struct TetherTray {
    cmd: async_channel::Sender<TrayCommand>,
    devices: Vec<TrayDevice>,
    daemon_available: bool,
    pixmaps: Vec<Icon>,
}

impl TetherTray {
    fn send(&self, cmd: TrayCommand) {
        if let Err(e) = self.cmd.send_blocking(cmd) {
            debug!("tray command dropped: {e}");
        }
    }

    fn device_label(d: &TrayDevice) -> String {
        let mut s = d.name.clone();
        if d.connected {
            let pct = util::battery_percent(d.battery_level);
            if !pct.is_empty() {
                s.push_str(" — ");
                s.push_str(&pct);
                if d.battery_charging {
                    s.push_str(" ⚡");
                }
            }
        } else if d.paired {
            // Translators: tray menu entry; {device} is the name of a phone.
            s = gettext_f("{device} — offline", &[("device", &d.name)]);
        } else {
            // Translators: tray menu entry; {device} is the name of a phone.
            s = gettext_f("{device} — not paired", &[("device", &d.name)]);
        }
        if d.unread_messages > 0 {
            s.push_str(" · ");
            // Translators: {n} is a number of unread messages; shown after
            // the name of a phone in the tray menu.
            s.push_str(&ngettext_f(
                "{n} unread",
                "{n} unread",
                d.unread_messages,
                &[("n", &d.unread_messages)],
            ));
        }
        if d.missed_calls > 0 {
            s.push_str(" · ");
            // Translators: {n} is a number of missed calls; shown after the
            // name of a phone in the tray menu.
            s.push_str(&ngettext_f(
                "{n} missed",
                "{n} missed",
                d.missed_calls,
                &[("n", &d.missed_calls)],
            ));
        }
        s
    }

    fn total_unread(&self) -> u32 {
        self.devices.iter().map(|d| d.unread_messages).sum()
    }
}

impl Tray for TetherTray {
    fn id(&self) -> String {
        APP_ID.to_owned()
    }

    fn title(&self) -> String {
        "Tetheron".to_owned()
    }

    fn icon_name(&self) -> String {
        if self.pixmaps.is_empty() {
            "phone-symbolic".to_owned()
        } else {
            String::new()
        }
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.pixmaps.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        let description = if !self.daemon_available {
            gettext("Tetheron service is not running")
        } else {
            let connected: Vec<String> = self
                .devices
                .iter()
                .filter(|d| d.connected)
                .map(Self::device_label)
                .collect();
            let mut text = if connected.is_empty() {
                if self.devices.iter().any(|d| d.paired) {
                    gettext("No phone connected")
                } else {
                    gettext("No phone paired yet")
                }
            } else {
                connected.join("\n")
            };
            let unread = self.total_unread();
            if unread > 0 && connected.len() != 1 {
                text.push('\n');
                text.push_str(&ngettext_f(
                    "{n} unread message",
                    "{n} unread messages",
                    unread,
                    &[("n", &unread)],
                ));
            }
            let missed: u32 = self.devices.iter().map(|d| d.missed_calls).sum();
            if missed > 0 && connected.len() != 1 {
                text.push('\n');
                text.push_str(&ngettext_f(
                    "{n} missed call",
                    "{n} missed calls",
                    missed,
                    &[("n", &missed)],
                ));
            }
            // Call state first: it is what the user cares about right now.
            let calls: Vec<String> = self
                .devices
                .iter()
                .filter(|d| !d.call_summary.is_empty())
                .map(|d| d.call_summary.clone())
                .collect();
            if !calls.is_empty() {
                text = format!("{}\n{text}", calls.join("\n"));
            }
            text
        };
        ToolTip {
            icon_name: String::new(),
            icon_pixmap: Vec::new(),
            title: "Tetheron".to_owned(),
            description,
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayCommand::Open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = Vec::new();
        // Live calls on top: one-click way back to the in-call window.
        for d in self.devices.iter().filter(|d| !d.call_summary.is_empty()) {
            let id = d.id.clone();
            let label = if d.in_call {
                // Translators: tray menu entry; {call} describes the call,
                // like "On a call with Ada".
                gettext_f("Return to call — {call}", &[("call", &d.call_summary)])
            } else {
                d.call_summary.clone()
            };
            items.push(
                StandardItem {
                    label,
                    icon_name: "call-start-symbolic".into(),
                    activate: Box::new(move |t: &mut Self| {
                        t.send(TrayCommand::OpenCall(id.clone()))
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        if !items.is_empty() {
            items.push(MenuItem::Separator);
        }
        items.push(
            StandardItem {
                label: gettext("Open Tetheron"),
                icon_name: "window-new-symbolic".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayCommand::Open)),
                ..Default::default()
            }
            .into(),
        );
        if !self.devices.is_empty() {
            items.push(MenuItem::Separator);
            for d in &self.devices {
                let id = d.id.clone();
                let mut sub: Vec<MenuItem<Self>> = vec![StandardItem {
                    // Translators: tray menu entry that opens the page of a phone.
                    label: gettext("Show"),
                    icon_name: "phone-symbolic".into(),
                    activate: Box::new({
                        let id = id.clone();
                        move |t: &mut Self| t.send(TrayCommand::OpenDevice(id.clone()))
                    }),
                    ..Default::default()
                }
                .into()];
                if d.has_messages && d.paired {
                    let label = if d.unread_messages > 0 {
                        ngettext_f(
                            "Messages ({n} unread)",
                            "Messages ({n} unread)",
                            d.unread_messages,
                            &[("n", &d.unread_messages)],
                        )
                    } else {
                        gettext("Messages")
                    };
                    sub.push(
                        StandardItem {
                            label,
                            icon_name: "chat-message-new-symbolic".into(),
                            activate: Box::new({
                                let id = id.clone();
                                move |t: &mut Self| t.send(TrayCommand::OpenMessages(id.clone()))
                            }),
                            ..Default::default()
                        }
                        .into(),
                    );
                }
                if d.has_calls && d.paired {
                    let label = if d.missed_calls > 0 {
                        ngettext_f(
                            "Calls ({n} missed)",
                            "Calls ({n} missed)",
                            d.missed_calls,
                            &[("n", &d.missed_calls)],
                        )
                    } else {
                        gettext("Calls")
                    };
                    sub.push(
                        StandardItem {
                            label,
                            icon_name: "call-start-symbolic".into(),
                            activate: Box::new({
                                let id = id.clone();
                                move |t: &mut Self| t.send(TrayCommand::OpenCalls(id.clone()))
                            }),
                            ..Default::default()
                        }
                        .into(),
                    );
                }
                if d.can_send_files {
                    sub.push(
                        StandardItem {
                            // Translators: {device} is the name of a phone.
                            label: gettext_f("Send files to {device}…", &[("device", &d.name)]),
                            icon_name: "document-send-symbolic".into(),
                            activate: Box::new({
                                let id = id.clone();
                                move |t: &mut Self| t.send(TrayCommand::SendFiles(id.clone()))
                            }),
                            ..Default::default()
                        }
                        .into(),
                    );
                }
                if d.can_send_clipboard {
                    sub.push(
                        StandardItem {
                            label: gettext("Send clipboard"),
                            icon_name: "edit-copy-symbolic".into(),
                            activate: Box::new({
                                let id = id.clone();
                                move |t: &mut Self| t.send(TrayCommand::SendClipboard(id.clone()))
                            }),
                            ..Default::default()
                        }
                        .into(),
                    );
                }
                if sub.len() == 1 {
                    // Nothing but "Show": a flat entry is friendlier than a submenu.
                    items.push(
                        StandardItem {
                            label: Self::device_label(d),
                            icon_name: util::battery_icon_name(d.battery_level, d.battery_charging)
                                .to_owned(),
                            activate: Box::new(move |t: &mut Self| {
                                t.send(TrayCommand::OpenDevice(id.clone()))
                            }),
                            ..Default::default()
                        }
                        .into(),
                    );
                } else {
                    items.push(
                        SubMenu {
                            label: Self::device_label(d),
                            icon_name: util::battery_icon_name(d.battery_level, d.battery_charging)
                                .to_owned(),
                            submenu: sub,
                            ..Default::default()
                        }
                        .into(),
                    );
                }
            }
        }
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: gettext("Pairing QR…"),
                icon_name: "qr-code-symbolic".into(),
                enabled: self.daemon_available,
                activate: Box::new(|t: &mut Self| t.send(TrayCommand::ShowQr)),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: gettext("Quit"),
                icon_name: "application-exit-symbolic".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayCommand::Quit)),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

/// Clonable handle the application keeps.
#[derive(Clone)]
pub struct TrayHandle {
    inner: ksni::Handle<TetherTray>,
}

impl TrayHandle {
    /// Push new state; the SNI properties are re-announced by ksni.
    pub fn update(&self, daemon_available: bool, devices: Vec<TrayDevice>) {
        let handle = self.inner.clone();
        tokio::spawn(async move {
            handle
                .update(move |t| {
                    t.daemon_available = daemon_available;
                    t.devices = devices;
                })
                .await;
        });
    }

    pub fn shutdown(&self) {
        let handle = self.inner.clone();
        tokio::spawn(async move {
            handle.shutdown().await;
        });
    }
}

/// Render the bundled app icon into ARGB32 pixmaps for hosts that cannot
/// resolve our icon name from the theme.
fn load_pixmaps() -> Vec<Icon> {
    use gtk::gdk_pixbuf::Pixbuf;
    let mut out = Vec::new();
    for size in [16, 22, 24, 32, 48] {
        let Ok(pb) = Pixbuf::from_resource_at_scale(
            "/org/tether/Tether/icons/scalable/apps/org.tether.Tether.svg",
            size,
            size,
            true,
        ) else {
            continue;
        };
        let pb = pb.apply_embedded_orientation().unwrap_or(pb);
        let (w, h) = (pb.width(), pb.height());
        let n = pb.n_channels() as usize;
        let stride = pb.rowstride() as usize;
        let has_alpha = pb.has_alpha();
        let Some(bytes) = pb.pixel_bytes() else {
            continue;
        };
        let src = bytes.as_ref();
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let p = y * stride + x * n;
                if p + 2 >= src.len() {
                    continue;
                }
                let a = if has_alpha && n >= 4 { src[p + 3] } else { 255 };
                // ARGB32 in network byte order.
                data.extend_from_slice(&[a, src[p], src[p + 1], src[p + 2]]);
            }
        }
        out.push(Icon {
            width: w,
            height: h,
            data,
        });
    }
    out
}

/// Register the tray. Fails when no StatusNotifierWatcher is available.
pub async fn spawn(cmd: async_channel::Sender<TrayCommand>) -> Result<TrayHandle, ksni::Error> {
    let tray = TetherTray {
        cmd,
        devices: Vec::new(),
        daemon_available: false,
        pixmaps: load_pixmaps(),
    };
    let inner = tray.spawn().await?;
    Ok(TrayHandle { inner })
}
