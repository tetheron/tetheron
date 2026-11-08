// SPDX-License-Identifier: GPL-3.0-or-later
//! A fake phone for local development: announces itself as a phone, pairs
//! (auto-confirming the SAS unless `--manual`), then streams battery and
//! notifications and prints what the desktop sends back.
//!
//! ```text
//! cargo run -p tether-core --example fake_phone -- --port 7361 --name "Fake Phone"
//! ```

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tether_core::proto::v1::envelope::Msg;
use tether_core::proto::v1::{self as pb};
use tether_core::{Core, CoreConfig, DeviceKind, Event, Paths};

struct Args {
    port: u16,
    name: String,
    manual: bool,
    dial: Option<String>,
    data_dir: PathBuf,
    beacon: bool,
}

fn parse_args() -> Args {
    let mut a = Args {
        port: 7361,
        name: "Fake Phone".into(),
        manual: false,
        dial: None,
        data_dir: std::env::temp_dir().join("tether-fake-phone"),
        beacon: true,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--port" => a.port = it.next().and_then(|v| v.parse().ok()).unwrap_or(a.port),
            "--name" => a.name = it.next().unwrap_or(a.name),
            "--manual" => a.manual = true,
            "--dial" => a.dial = it.next(),
            "--data" => a.data_dir = it.next().map(PathBuf::from).unwrap_or(a.data_dir),
            "--no-beacon" => a.beacon = false,
            _ => {
                eprintln!("usage: fake_phone [--port N] [--name S] [--manual] [--dial host:port] [--data DIR] [--no-beacon]");
                std::process::exit(2);
            }
        }
    }
    a
}

/// Minimal valid PNG (stored deflate) so desktop notification servers can show it.
fn tiny_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    0xedb8_8320 ^ (crc >> 1)
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc32(&c).to_be_bytes());
    }
    let mut raw = Vec::with_capacity((h * (1 + 3 * w)) as usize);
    for _ in 0..h {
        raw.push(0u8); // filter byte: none
        raw.extend((0..w).flat_map(|_| rgb));
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    let mut z = vec![0x78, 0x01, 0x01];
    z.extend_from_slice(&(raw.len() as u16).to_le_bytes());
    z.extend_from_slice(&(!(raw.len() as u16)).to_le_bytes());
    z.extend_from_slice(&raw);
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args = parse_args();
    let mut cfg = CoreConfig::new(Paths::with_root(&args.data_dir), args.name.clone());
    cfg.kind = DeviceKind::Phone;
    cfg.port = args.port;
    cfg.beacon_port = if args.beacon {
        Some(tether_proto::DEFAULT_PORT)
    } else {
        None
    };
    cfg.assume_peer_port = Some(tether_proto::DEFAULT_PORT);
    let core = Core::start(cfg).await?;
    let mut rx = core.subscribe();
    println!(
        "fake phone {} id {} on port {}",
        args.name,
        core.self_id(),
        core.listen_port()
    );
    if let Some(addr) = &args.dial {
        core.add_manual_address(addr).await?;
    }

    let icon = tiny_png(48, 48, [0x3a, 0x86, 0xff]);
    let icon_hash = hex::encode(Sha256::digest(&icon));
    let mut counter = 0u32;
    let mut ticker = tokio::time::interval(Duration::from_secs(20));
    ticker.tick().await;

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = ticker.tick() => {
                for d in core.devices().into_iter().filter(|d| d.paired && d.connected) {
                    counter += 1;
                    let level = 100u32.saturating_sub(counter * 7 % 100);
                    let _ = core.send(&d.id, Msg::Battery(pb::Battery { level, charging: counter.is_multiple_of(4), low: level <= 15 }));
                    let _ = core.send(&d.id, Msg::NotificationPosted(pb::NotificationPosted {
                        key: format!("0|org.fake.chat|{counter}"),
                        package: "org.fake.chat".into(),
                        app_name: "Fake Chat".into(),
                        title: "Alice".into(),
                        text: format!("message number {counter}"),
                        when_ms: tether_core::now_ms(),
                        conversation: true,
                        clearable: true,
                        has_content_intent: true,
                        icon_hash: icon_hash.clone(),
                        actions: vec![
                            pb::NotificationAction { index: 0, title: "Reply".into(), remote_input: true, result_key: "text".into(), placeholder: "Reply to Alice".into() },
                            pb::NotificationAction { index: 1, title: "Mark read".into(), remote_input: false, result_key: String::new(), placeholder: String::new() },
                        ],
                        ..Default::default()
                    }));
                    println!("-> {}: battery {level}% + notification #{counter}", d.name);
                }
            }
            ev = rx.recv() => {
                let Ok(ev) = ev else { break };
                match ev {
                    Event::DeviceAdded(id) => println!("device added {}", &id[..8]),
                    Event::DeviceChanged(id) => {
                        if let Some(d) = core.device(&id) {
                            println!("device {} {:?} paired={} connected={} reachable={} state={}", &id[..8], d.name, d.paired, d.connected, d.reachable, d.pair_state);
                        }
                    }
                    Event::PairingSasReady { device_id, sas, .. } => {
                        println!("SAS for {}: {}", &device_id[..8], sas);
                        if args.manual {
                            print!("confirm? [y/N] ");
                            std::io::stdout().flush()?;
                            let mut line = String::new();
                            std::io::stdin().read_line(&mut line)?;
                            if line.trim() == "y" { core.confirm_pair(&device_id)?; } else { core.reject_pair(&device_id)?; }
                        } else {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            println!("auto-confirming");
                            core.confirm_pair(&device_id)?;
                        }
                    }
                    Event::PairingFinished { device_id, success, reason } => {
                        println!("pairing with {} finished: success={success} {reason}", &device_id[..8]);
                        if success {
                            let _ = core.send(&device_id, Msg::DeviceInfo(pb::DeviceInfo {
                                model: "SM-F4K3".into(), manufacturer: "Fake".into(), os_version: "Android 14".into(), sdk_int: 34, phone_number: String::new(),
                            }));
                            let _ = core.send(&device_id, Msg::Battery(pb::Battery { level: 73, charging: false, low: false }));
                            ticker.reset_immediately();
                        }
                    }
                    Event::BlobRequested { device_id, hash } => {
                        if hash == icon_hash {
                            let _ = core.send(&device_id, Msg::Blob(pb::Blob { hash, mime: "image/png".into(), data: icon.clone(), not_found: false }));
                        } else {
                            let _ = core.send(&device_id, Msg::Blob(pb::Blob { hash, mime: String::new(), data: vec![], not_found: true }));
                        }
                    }
                    Event::NotificationActionRequested { device_id, key, index, reply_text } => {
                        println!("<- {} action on {key}: index {index} text {reply_text:?}", &device_id[..8]);
                        if index >= 0 {
                            let _ = core.send(&device_id, Msg::NotificationRemoved(pb::NotificationRemoved { key, reason: 1 }));
                        }
                    }
                    Event::NotificationDismissRequested { device_id, key } => {
                        println!("<- {} dismiss {key}", &device_id[..8]);
                        let _ = core.send(&device_id, Msg::NotificationRemoved(pb::NotificationRemoved { key, reason: 2 }));
                    }
                    other => println!("event: {other:?}"),
                }
            }
        }
    }
    core.shutdown();
    Ok(())
}
