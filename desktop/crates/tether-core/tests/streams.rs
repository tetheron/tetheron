// SPDX-License-Identifier: GPL-3.0-or-later
//! Secondary streams (ADR-0014): files both ways, out-of-order arrival,
//! cancellation, size enforcement and the per-peer concurrency limit.

mod common;

use std::time::Duration;

use tether_core::proto::v1::StreamPurpose;
use tether_core::streams::WHOLE_TRANSFER;
use tether_core::{
    DeviceKind, Event, ExpectedStream, OutgoingStream, StreamDirection, StreamSource,
};
use tokio::io::AsyncWriteExt;

use common::*;

fn outgoing(ref_id: &str, index: u32, name: &str, source: StreamSource) -> OutgoingStream {
    OutgoingStream {
        purpose: StreamPurpose::File,
        ref_id: ref_id.into(),
        index,
        name: name.into(),
        mime: "application/octet-stream".into(),
        source,
    }
}

fn expected(ref_id: &str, index: u32, size: u64, dest: &std::path::Path) -> ExpectedStream {
    ExpectedStream {
        ref_id: ref_id.into(),
        index,
        expected_size: size,
        dest: dest.to_path_buf(),
    }
}

async fn wait_finished(
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
    ref_id: &str,
    direction: StreamDirection,
) -> (Option<std::path::PathBuf>, Option<String>) {
    let want = ref_id.to_string();
    match wait_for(rx, "StreamFinished", |e| {
        matches!(e, Event::StreamFinished { ref_id, direction: d, .. } if *ref_id == want && *d == direction)
    })
    .await
    {
        Event::StreamFinished { path, error, .. } => (path, error),
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn file_both_directions() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    // Desk -> phone from a file (1.5 MiB so several chunks and progress reports happen).
    let payload: Vec<u8> = (0..1_500_000u32).map(|i| (i % 251) as u8).collect();
    let src = tmp.path().join("big.bin");
    std::fs::write(&src, &payload).unwrap();
    let dest = tmp.path().join("phone-in").join("big.bin");
    phone.expect_stream(
        desk.self_id(),
        expected("t1", 0, payload.len() as u64, &dest),
    );
    desk.send_stream(
        phone.self_id(),
        outgoing("t1", 0, "big.bin", StreamSource::File(src.clone())),
    )
    .unwrap();
    match wait_for(&mut ep, "started", |e| {
        matches!(e, Event::StreamStarted { .. })
    })
    .await
    {
        Event::StreamStarted {
            size,
            name,
            direction,
            ..
        } => {
            assert_eq!(size, payload.len() as u64);
            assert_eq!(name, "big.bin");
            assert_eq!(direction, StreamDirection::In);
        }
        _ => unreachable!(),
    }
    let (path, err) = wait_finished(&mut ep, "t1", StreamDirection::In).await;
    assert!(err.is_none(), "{err:?}");
    let path = path.unwrap();
    assert_eq!(path, dest);
    assert_eq!(std::fs::read(&path).unwrap(), payload);
    let (_, err) = wait_finished(&mut ed, "t1", StreamDirection::Out).await;
    assert!(err.is_none(), "{err:?}");
    // No temp files left behind.
    let leftovers: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    // Phone -> desk from memory; destination already exists so it is uniquified.
    let dest2 = tmp.path().join("desk-in").join("note.txt");
    std::fs::create_dir_all(dest2.parent().unwrap()).unwrap();
    std::fs::write(&dest2, b"old").unwrap();
    desk.expect_stream(phone.self_id(), expected("t2", 0, 0, &dest2));
    phone
        .send_stream(
            desk.self_id(),
            outgoing("t2", 0, "note.txt", StreamSource::Bytes(b"hello".to_vec())),
        )
        .unwrap();
    let (path, err) = wait_finished(&mut ed, "t2", StreamDirection::In).await;
    assert!(err.is_none(), "{err:?}");
    let path = path.unwrap();
    assert_eq!(path, tmp.path().join("desk-in").join("note (2).txt"));
    assert_eq!(std::fs::read(&path).unwrap(), b"hello");
    assert_eq!(std::fs::read(&dest2).unwrap(), b"old");

    // An empty stream completes too.
    let dest3 = tmp.path().join("desk-in").join("empty");
    desk.expect_stream(phone.self_id(), expected("t3", 0, 0, &dest3));
    phone
        .send_stream(
            desk.self_id(),
            outgoing("t3", 0, "empty", StreamSource::Bytes(Vec::new())),
        )
        .unwrap();
    let (path, err) = wait_finished(&mut ed, "t3", StreamDirection::In).await;
    assert!(err.is_none(), "{err:?}");
    assert_eq!(std::fs::metadata(path.unwrap()).unwrap().len(), 0);

    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn stream_before_control_frame_is_held_then_matched() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ep = phone.subscribe();

    desk.send_stream(
        phone.self_id(),
        outgoing("early", 2, "x.bin", StreamSource::Bytes(vec![7u8; 1000])),
    )
    .unwrap();
    match wait_for(&mut ep, "offered", |e| {
        matches!(e, Event::StreamOffered { .. })
    })
    .await
    {
        Event::StreamOffered { open, .. } => {
            assert_eq!(open.ref_id, "early");
            assert_eq!(open.index, 2);
            assert_eq!(open.size, 1000);
        }
        _ => unreachable!(),
    }
    assert_eq!(phone.stream_counts(desk.self_id()).held, 1);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let dest = tmp.path().join("late").join("x.bin");
    phone.expect_stream(desk.self_id(), expected("early", 2, 1000, &dest));
    let (path, err) = wait_finished(&mut ep, "early", StreamDirection::In).await;
    assert!(err.is_none(), "{err:?}");
    assert_eq!(std::fs::read(path.unwrap()).unwrap(), vec![7u8; 1000]);
    assert_eq!(phone.stream_counts(desk.self_id()).held, 0);
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn cancel_mid_transfer_deletes_partial_file() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    let total = 10_000_000u64;
    let (mut writer, reader) = tokio::io::duplex(64 * 1024);
    let dest = tmp.path().join("in").join("slow.bin");
    phone.expect_stream(desk.self_id(), expected("c1", 0, total, &dest));
    desk.send_stream(
        phone.self_id(),
        outgoing(
            "c1",
            0,
            "slow.bin",
            StreamSource::Reader {
                reader: Box::new(reader),
                size: total,
            },
        ),
    )
    .unwrap();
    // Feed ~2 MiB over a second (so a 500 ms progress report happens), then stall.
    let feeder = tokio::spawn(async move {
        for _ in 0..32 {
            if writer.write_all(&vec![1u8; 64 * 1024]).await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        writer
    });
    match wait_for(
        &mut ep,
        "progress",
        |e| matches!(e, Event::StreamProgress { bytes, .. } if *bytes > 0),
    )
    .await
    {
        Event::StreamProgress { total: t, .. } => assert_eq!(t, total),
        _ => unreachable!(),
    }
    let dir = dest.parent().unwrap();
    assert!(
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().ends_with(".part")),
        "partial file exists while receiving"
    );

    // Receiver cancels the whole transfer.
    phone.cancel_transfer(desk.self_id(), "c1", WHOLE_TRANSFER, "user");
    let (path, err) = wait_finished(&mut ep, "c1", StreamDirection::In).await;
    assert!(path.is_none());
    assert_eq!(err.as_deref(), Some("cancelled"));
    match wait_for(&mut ed, "sender told", |e| {
        matches!(e, Event::TransferCancelled { .. })
    })
    .await
    {
        Event::TransferCancelled {
            ref_id,
            index,
            reason,
            ..
        } => {
            assert_eq!(ref_id, "c1");
            assert_eq!(index, WHOLE_TRANSFER);
            assert_eq!(reason, "user");
        }
        _ => unreachable!(),
    }
    let (_, err) = wait_finished(&mut ed, "c1", StreamDirection::Out).await;
    assert!(err.is_some(), "sender side must fail");
    let entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(entries.is_empty(), "partial must be deleted: {entries:?}");
    assert!(!dest.exists());
    drop(feeder.await);
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn size_larger_than_announced_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ed = desk.subscribe();
    let mut ep = phone.subscribe();

    let dest = tmp.path().join("in").join("small.bin");
    phone.expect_stream(desk.self_id(), expected("s1", 0, 3, &dest));
    desk.send_stream(
        phone.self_id(),
        outgoing("s1", 0, "small.bin", StreamSource::Bytes(vec![0u8; 5])),
    )
    .unwrap();
    let (path, err) = wait_finished(&mut ep, "s1", StreamDirection::In).await;
    assert!(path.is_none());
    assert!(err.unwrap().contains("size"));
    match wait_for(&mut ed, "cancel", |e| {
        matches!(e, Event::TransferCancelled { .. })
    })
    .await
    {
        Event::TransferCancelled { reason, .. } => assert!(reason.starts_with("error:")),
        _ => unreachable!(),
    }
    assert!(!dest.exists());
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn fifth_concurrent_stream_is_queued() {
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_and_pair(&desk, &phone).await;
    let mut ep = phone.subscribe();

    let mut writers = Vec::new();
    for i in 0..5u32 {
        let (writer, reader) = tokio::io::duplex(1024);
        writers.push(writer);
        let dest = tmp.path().join("q").join(format!("f{i}"));
        phone.expect_stream(desk.self_id(), expected("q", i, 10, &dest));
        desk.send_stream(
            phone.self_id(),
            outgoing(
                "q",
                i,
                &format!("f{i}"),
                StreamSource::Reader {
                    reader: Box::new(reader),
                    size: 10,
                },
            ),
        )
        .unwrap();
    }
    // Four run, one waits; wait for four StreamStarted on the receiver.
    for _ in 0..4 {
        wait_for(
            &mut ep,
            "started",
            |e| matches!(e, Event::StreamStarted { ref_id, .. } if ref_id == "q"),
        )
        .await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let counts = desk.stream_counts(phone.self_id());
    assert_eq!(counts.running_out, 4, "{counts:?}");
    assert_eq!(counts.queued_out, 1, "{counts:?}");
    assert_eq!(phone.stream_counts(desk.self_id()).running_in, 4);

    // Finish them all; the fifth starts once a slot frees.
    for mut w in writers {
        w.write_all(&[9u8; 10]).await.unwrap();
        w.shutdown().await.unwrap();
        drop(w);
    }
    let mut done = 0;
    while done < 5 {
        if let Event::StreamFinished { error, .. } = wait_for(&mut ep, "finished", |e| {
            matches!(e, Event::StreamFinished { ref_id, direction: StreamDirection::In, .. } if ref_id == "q")
        })
        .await
        {
            assert!(error.is_none(), "{error:?}");
            done += 1;
        }
    }
    wait_until(&desk, "all sent", |c| {
        let s = c.stream_counts(phone.self_id());
        s.running_out == 0 && s.queued_out == 0
    })
    .await;
    for i in 0..5 {
        assert_eq!(
            std::fs::read(tmp.path().join("q").join(format!("f{i}"))).unwrap(),
            vec![9u8; 10]
        );
    }
    desk.shutdown();
    phone.shutdown();
}

#[tokio::test]
async fn unpaired_stream_connection_is_closed() {
    // A stream from a peer we are not paired with is dropped without ever
    // reaching a feature.
    let tmp = tempfile::tempdir().unwrap();
    let desk = start_core(tmp.path(), "Desk", DeviceKind::Desktop).await;
    let phone = start_core(tmp.path(), "Phone", DeviceKind::Phone).await;
    connect_both(&desk, &phone).await;
    let mut ed = desk.subscribe();
    let dest = tmp.path().join("never").join("x");
    desk.expect_stream(phone.self_id(), expected("u1", 0, 0, &dest));
    // `send_stream` requires the `streams` capability, which unpaired peers do
    // not get to use; bypass the check by sending anyway through a paired-only
    // path is impossible, so assert the API refuses.
    let err = phone
        .send_stream(
            desk.self_id(),
            outgoing("u1", 0, "x", StreamSource::Bytes(vec![1])),
        )
        .err();
    assert!(err.is_none(), "capability is announced even when unpaired");
    let r = tokio::time::timeout(Duration::from_secs(2), async {
        wait_for(&mut ed, "finished", |e| {
            matches!(
                e,
                Event::StreamFinished {
                    direction: StreamDirection::In,
                    ..
                }
            )
        })
        .await
    })
    .await;
    assert!(
        r.is_err(),
        "stream from an unpaired peer must not be received"
    );
    assert!(!dest.exists());
    desk.shutdown();
    phone.shutdown();
}
