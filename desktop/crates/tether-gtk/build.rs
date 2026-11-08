// SPDX-License-Identifier: GPL-3.0-or-later
//! Compiles `data/tether.gresource.xml` into a GResource bundle that is
//! embedded in the binary via `gio::resources_register_include!`.

fn main() {
    glib_build_tools::compile_resources(&["data"], "data/tether.gresource.xml", "tether.gresource");
    println!("cargo:rerun-if-changed=data");
}
