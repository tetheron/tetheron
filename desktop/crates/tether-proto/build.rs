use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let proto_root = manifest_dir.join("../../../proto");
    let files: Vec<PathBuf> = [
        "common.proto",
        "pairing.proto",
        "device.proto",
        "notifications.proto",
        "blobs.proto",
        "messages.proto",
        "contacts.proto",
        "media.proto",
        "misc.proto",
        "files.proto",
        "photos.proto",
        "calls.proto",
        "enhance.proto",
        "shell.proto",
        "envelope.proto",
    ]
    .iter()
    .map(|f| proto_root.join("tether/v1").join(f))
    .collect();
    for f in &files {
        println!("cargo:rerun-if-changed={}", f.display());
    }
    let fds = protox::compile(&files, [&proto_root]).expect("protox compile");
    prost_build::Config::new()
        .compile_fds(fds)
        .expect("prost codegen");
}
