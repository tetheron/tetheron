// SPDX-License-Identifier: GPL-3.0-or-later
//! Best-effort "always on top, top-right corner" for the incoming-call
//! banner on X11. GTK 4 dropped `gtk_window_set_keep_above()` and window
//! positioning, so on X11 we read the window's XID (GDK's X11 backend is part
//! of libgtk-4, which we already link) and ask the window manager through
//! `wmctrl` (`_NET_WM_STATE_ABOVE` + a move). Without `wmctrl`, or on
//! Wayland, nothing happens and the banner is a normal presented window.

use gtk::glib;
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use tracing::debug;

extern "C" {
    // gdk/x11/gdkx11surface.h; exported by libgtk-4.so.1.
    fn gdk_x11_surface_get_xid(surface: *mut gtk::gdk::ffi::GdkSurface) -> std::os::raw::c_ulong;
}

/// The window's X11 id, or `None` on other backends.
fn xid(window: &gtk::Window) -> Option<u64> {
    let surface = window.surface()?;
    let x11 = glib::Type::from_name("GdkX11Surface")?;
    if !surface.type_().is_a(x11) {
        return None;
    }
    // SAFETY: `surface` is a live GdkX11Surface (checked above); the call only
    // reads its XID field.
    let id = unsafe { gdk_x11_surface_get_xid(surface.to_glib_none().0) };
    (id != 0).then_some(id as u64)
}

/// Run the `wmctrl` invocations in order, then repeat the first one once
/// more after a short delay: a `_NET_WM_STATE` request sent before the
/// window manager finished managing the new window is silently dropped.
fn run(commands: Vec<Vec<String>>) {
    let _guard = crate::runtime().enter();
    tokio::spawn(async move {
        let once = |args: Vec<String>| async move {
            match tokio::process::Command::new("wmctrl")
                .args(&args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .await
            {
                Ok(s) if s.success() => true,
                Ok(s) => {
                    debug!(?args, "wmctrl exited with {s}");
                    false
                }
                Err(e) => {
                    debug!("wmctrl not available: {e}");
                    false
                }
            }
        };
        let first = commands.first().cloned();
        for args in commands {
            if !once(args).await {
                return;
            }
        }
        if let Some(args) = first {
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            once(args).await;
        }
    });
}

/// Keep `window` above others and move it to the top-right of its monitor.
pub fn keep_above_top_right(window: &gtk::Window) {
    let Some(id) = xid(window) else {
        return;
    };
    let hex = format!("0x{id:08x}");
    let above: Vec<String> = vec![
        "-i".into(),
        "-r".into(),
        hex.clone(),
        "-b".into(),
        "add,above".into(),
    ];
    let Some(surface) = window.surface() else {
        return;
    };
    let Some(monitor) = gtk::prelude::WidgetExt::display(window).monitor_at_surface(&surface)
    else {
        return;
    };
    let geo = monitor.geometry();
    let scale = monitor.scale_factor().max(1);
    let width = window.width().max(360);
    let x = (geo.x() + geo.width() - width - 24) * scale;
    let y = (geo.y() + 48) * scale;
    let mv: Vec<String> = vec![
        "-i".into(),
        "-r".into(),
        hex,
        "-e".into(),
        format!("0,{x},{y},-1,-1"),
    ];
    run(vec![above, mv]);
}

/// Is this window on X11 (so [`set_keep_above`] can work)?
pub fn is_x11(window: &gtk::Window) -> bool {
    match glib::Type::from_name("GdkX11Display") {
        Some(x11) => gtk::prelude::WidgetExt::display(window).type_().is_a(x11),
        None => false,
    }
}

/// Ask the window manager to keep `window` above others, or stop doing so.
/// X11 with `wmctrl` only; silently does nothing elsewhere.
pub fn set_keep_above(window: &gtk::Window, above: bool) {
    let Some(id) = xid(window) else {
        return;
    };
    run(vec![vec![
        "-i".into(),
        "-r".into(),
        format!("0x{id:08x}"),
        "-b".into(),
        if above { "add,above" } else { "remove,above" }.into(),
    ]]);
}

#[repr(C)]
struct XClassHint {
    res_name: *mut std::os::raw::c_char,
    res_class: *mut std::os::raw::c_char,
}

extern "C" {
    // gdk/x11/gdkx11display.h; exported by libgtk-4.so.1.
    fn gdk_x11_display_get_xdisplay(
        display: *mut gtk::gdk::ffi::GdkDisplay,
    ) -> *mut std::ffi::c_void;
    // gdk/wayland/gdkwaylandtoplevel.h; exported by libgtk-4.so.1.
    fn gdk_wayland_toplevel_set_application_id(
        toplevel: *mut gtk::gdk::ffi::GdkSurface,
        application_id: *const std::os::raw::c_char,
    );
}

#[link(name = "X11")]
extern "C" {
    fn XSetClassHint(
        display: *mut std::ffi::c_void,
        window: std::os::raw::c_ulong,
        hints: *mut XClassHint,
    ) -> std::os::raw::c_int;
}

/// Give one window its own class (X11 `WM_CLASS`, Wayland application id),
/// so docks and task switchers group it apart from the Tether window and
/// match it with a launcher whose `StartupWMClass` is `class`. GTK 4 has no
/// API for this; call it once the window is realised. Does nothing on other
/// backends.
pub fn set_window_class(window: &gtk::Window, class: &str) {
    let Ok(c_class) = std::ffi::CString::new(class) else {
        return;
    };
    let Some(surface) = window.surface() else {
        return;
    };
    if let Some(id) = xid(window) {
        let display = gtk::prelude::WidgetExt::display(window);
        // SAFETY: the display is a GdkX11Display (the surface is an X11
        // surface, checked by `xid`); Xlib copies the strings.
        unsafe {
            let xdisplay = gdk_x11_display_get_xdisplay(display.to_glib_none().0);
            if !xdisplay.is_null() {
                let mut hint = XClassHint {
                    res_name: c_class.as_ptr() as *mut _,
                    res_class: c_class.as_ptr() as *mut _,
                };
                XSetClassHint(xdisplay, id as std::os::raw::c_ulong, &mut hint);
            }
        }
        return;
    }
    let is_wayland_toplevel =
        glib::Type::from_name("GdkWaylandToplevel").is_some_and(|t| surface.type_().is_a(t));
    if is_wayland_toplevel {
        // SAFETY: `surface` is a live GdkWaylandToplevel (checked above);
        // GDK copies the string.
        unsafe {
            gdk_wayland_toplevel_set_application_id(surface.to_glib_none().0, c_class.as_ptr());
        }
        debug!(class, "set the Wayland application id of a window");
    }
}
