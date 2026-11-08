// SPDX-License-Identifier: GPL-3.0-or-later
//! Resolution-independent `GdkPaintable` that draws a QR code with a quiet
//! zone. Rendering with plain colour nodes keeps the modules crisp at every
//! scale factor without rasterising to a texture first.

use std::cell::RefCell;

use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use qrcode::{Color, EcLevel, QrCode};

/// Modules of blank margin on every side (the QR spec asks for 4).
const QUIET_ZONE: usize = 4;
/// Smallest requested edge length in logical pixels.
const MIN_SIZE: i32 = 320;
/// Minimum logical pixels per module so the code stays scannable.
const MIN_MODULE_PX: i32 = 4;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct QrPaintable {
        /// Dark modules, row-major, `width * width` entries (no quiet zone).
        pub modules: RefCell<Vec<bool>>,
        pub width: std::cell::Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for QrPaintable {
        const NAME: &'static str = "TetherQrPaintable";
        type Type = super::QrPaintable;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for QrPaintable {}

    impl PaintableImpl for QrPaintable {
        fn flags(&self) -> gdk::PaintableFlags {
            gdk::PaintableFlags::SIZE | gdk::PaintableFlags::CONTENTS
        }

        fn intrinsic_width(&self) -> i32 {
            self.obj().intrinsic_size()
        }

        fn intrinsic_height(&self) -> i32 {
            self.obj().intrinsic_size()
        }

        fn intrinsic_aspect_ratio(&self) -> f64 {
            1.0
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            let Some(snapshot) = snapshot.downcast_ref::<gtk::Snapshot>() else {
                return;
            };
            let white = gdk::RGBA::WHITE;
            let black = gdk::RGBA::BLACK;
            snapshot.append_color(
                &white,
                &graphene::Rect::new(0.0, 0.0, width as f32, height as f32),
            );

            let n = self.width.get();
            if n == 0 {
                return;
            }
            let total = (n + 2 * QUIET_ZONE) as f64;
            let edge = width.min(height);
            // Integer cell size when possible → pixel-aligned modules, no seams.
            let cell = if edge >= total {
                (edge / total).floor()
            } else {
                edge / total
            };
            let used = cell * total;
            let ox = ((width - used) / 2.0 + cell * QUIET_ZONE as f64) as f32;
            let oy = ((height - used) / 2.0 + cell * QUIET_ZONE as f64) as f32;
            let cell_f = cell as f32;

            let modules = self.modules.borrow();
            for y in 0..n {
                let row = &modules[y * n..(y + 1) * n];
                let mut x = 0;
                while x < n {
                    if !row[x] {
                        x += 1;
                        continue;
                    }
                    // Merge a horizontal run of dark modules into one rectangle.
                    let start = x;
                    while x < n && row[x] {
                        x += 1;
                    }
                    let rect = graphene::Rect::new(
                        ox + start as f32 * cell_f,
                        oy + y as f32 * cell_f,
                        (x - start) as f32 * cell_f,
                        cell_f,
                    );
                    snapshot.append_color(&black, &rect);
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct QrPaintable(ObjectSubclass<imp::QrPaintable>) @implements gdk::Paintable;
}

impl Default for QrPaintable {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl QrPaintable {
    /// Encode `data` (error-correction level M). Returns `None` if it does not fit.
    pub fn new(data: &str) -> Option<Self> {
        let code = QrCode::with_error_correction_level(data.as_bytes(), EcLevel::M).ok()?;
        let p = Self::default();
        p.set_code(&code);
        Some(p)
    }

    fn set_code(&self, code: &QrCode) {
        let width = code.width();
        let modules: Vec<bool> = code
            .to_colors()
            .into_iter()
            .map(|c| c == Color::Dark)
            .collect();
        let imp = self.imp();
        *imp.modules.borrow_mut() = modules;
        imp.width.set(width);
        // Flags declare STATIC_SIZE | STATIC_CONTENTS: the code is set exactly
        // once, before the paintable is handed to a widget, so no invalidation.
    }

    /// Number of modules per side (without quiet zone).
    pub fn module_count(&self) -> usize {
        self.imp().width.get()
    }

    fn intrinsic_size(&self) -> i32 {
        let n = self.imp().width.get();
        if n == 0 {
            return MIN_SIZE;
        }
        let total = (n + 2 * QUIET_ZONE) as i32;
        let by_min_module = total * MIN_MODULE_PX;
        // Round up to a multiple of `total` so cells are integral at 1x.
        let cells = (MIN_SIZE + total - 1) / total;
        (cells * total).max(by_min_module)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_pairing_uri() {
        let uri = "tether://pair?v=1&id=5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915&n=mint&a=192.168.1.10:7360&s=AAECAwQFBgcICQoLDA0ODw";
        let code = QrCode::with_error_correction_level(uri.as_bytes(), EcLevel::M).unwrap();
        assert!(code.width() >= 21);
        assert_eq!(code.to_colors().len(), code.width() * code.width());
    }
}
