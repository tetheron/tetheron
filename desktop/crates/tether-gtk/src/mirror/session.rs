// SPDX-License-Identifier: GPL-3.0-or-later
//! One mirror connection: the file descriptor from `StartMirror`, a reader
//! thread that parses records and hands them to a [`RecordHandler`], and a
//! writer thread for input records. Video and input never touch the GTK main
//! loop on their way in or out.

use std::io::Write;
use std::net::Shutdown;
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread::JoinHandle;

use tether_proto::v1::{InputEvent, MirrorMeta};
use tracing::debug;

use super::framing::{encode_input, read_records, MirrorRecord, ReadEnd, VideoPacket};
use crate::i18n::{gettext, gettext_f};

/// Receives the records of a connection on the reader thread.
pub trait RecordHandler: Send + 'static {
    /// A stream starts or restarts with a new size.
    fn meta(&mut self, meta: &MirrorMeta);
    fn video(&mut self, packet: VideoPacket);
    /// The connection is over; nothing is called after this.
    fn ended(&mut self, end: ReadEnd);
}

/// Human text for why a connection ended.
pub fn end_text(end: &ReadEnd) -> String {
    match end {
        ReadEnd::Eof | ReadEnd::Stopped => gettext("The connection to the phone was closed."),
        // Translators: {error} is a technical reason in English.
        ReadEnd::Io(kind) => gettext_f(
            "The connection to the phone was lost ({error}).",
            &[("error", &kind)],
        ),
        // Translators: {error} is a technical reason in English.
        ReadEnd::Framing(e) => gettext_f(
            "The phone sent data Tetheron does not understand ({error}).",
            &[("error", &e)],
        ),
    }
}

/// The desktop end of a MIRROR connection. Dropping it closes the connection.
pub struct MirrorConnection {
    /// Kept for `shutdown`, which also unblocks the reader thread.
    stream: UnixStream,
    input: Option<mpsc::Sender<Vec<u8>>>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
}

impl MirrorConnection {
    /// Take over `fd` and start the reader and writer threads.
    pub fn open(fd: OwnedFd, mut handler: impl RecordHandler) -> std::io::Result<Self> {
        // The daemon may hand over a TCP or a Unix socket; only read, write,
        // shutdown and the blocking flag are used, which work on either.
        let stream = UnixStream::from(fd);
        stream.set_nonblocking(false)?;
        let read_half = stream.try_clone()?;
        let mut write_half = stream.try_clone()?;

        let reader = std::thread::Builder::new()
            .name("tether-mirror-read".into())
            .spawn(move || {
                let end = read_records(read_half, |record| {
                    match record {
                        MirrorRecord::Meta(meta) => handler.meta(&meta),
                        MirrorRecord::Video(packet) => handler.video(packet),
                        MirrorRecord::Unknown(_) => {}
                    }
                    ControlFlow::Continue(())
                });
                debug!(?end, "mirror connection ended");
                handler.ended(end);
            })?;

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let writer = std::thread::Builder::new()
            .name("tether-mirror-write".into())
            .spawn(move || {
                for record in rx {
                    if let Err(e) = write_half.write_all(&record) {
                        debug!("mirror input write failed: {e}");
                        break;
                    }
                }
            })?;

        Ok(Self {
            stream,
            input: Some(tx),
            reader: Some(reader),
            writer: Some(writer),
        })
    }

    /// Queue an input event (kind-3 record). Never blocks.
    pub fn send(&self, event: &InputEvent) {
        if let Some(tx) = &self.input {
            let _ = tx.send(encode_input(event));
        }
    }

    /// Close both directions; the reader thread reports `ended` and exits.
    pub fn close(&mut self) {
        self.input.take();
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl Drop for MirrorConnection {
    fn drop(&mut self) {
        self.close();
        // The writer ends with its channel. The reader ends with the
        // shutdown, but may be inside the handler waiting for the main
        // thread, so it is not joined from here.
        if let Some(w) = self.writer.take() {
            let _ = w.join();
        }
        self.reader.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mirror::framing::{decode_input, encode_meta, RecordParser, KIND_INPUT};
    use crate::mirror::input::text_event;
    use std::io::Read;
    use std::sync::mpsc::{channel, Sender};
    use std::time::Duration;
    use tether_proto::v1::input_event;

    #[derive(Debug, PartialEq)]
    enum Seen {
        Meta(u32, u32),
        Video(u64, usize),
        Ended(ReadEnd),
    }

    struct Recorder(Sender<Seen>);

    impl RecordHandler for Recorder {
        fn meta(&mut self, meta: &MirrorMeta) {
            let _ = self.0.send(Seen::Meta(meta.width, meta.height));
        }
        fn video(&mut self, packet: VideoPacket) {
            let _ = self.0.send(Seen::Video(packet.pts_us, packet.data.len()));
        }
        fn ended(&mut self, end: ReadEnd) {
            let _ = self.0.send(Seen::Ended(end));
        }
    }

    #[test]
    fn records_in_input_out_and_clean_shutdown() {
        let (mut phone, desktop) = UnixStream::pair().unwrap();
        // As if the daemon had left its end non-blocking.
        desktop.set_nonblocking(true).unwrap();
        let (tx, rx) = channel();
        let mut conn = MirrorConnection::open(OwnedFd::from(desktop), Recorder(tx)).unwrap();
        let wait = Duration::from_secs(5);

        phone
            .write_all(&encode_meta(&MirrorMeta {
                codec: 1,
                width: 1080,
                height: 2340,
                rotation: 0,
                display_id: 0,
            }))
            .unwrap();
        let packet = VideoPacket {
            pts_us: 42,
            config: false,
            key: true,
            data: vec![7; 3000],
        };
        // Split a record over two writes.
        let bytes = packet.to_record();
        phone.write_all(&bytes[..10]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        phone.write_all(&bytes[10..]).unwrap();
        assert_eq!(rx.recv_timeout(wait).unwrap(), Seen::Meta(1080, 2340));
        assert_eq!(rx.recv_timeout(wait).unwrap(), Seen::Video(42, 3000));

        // Input travels the other way as kind-3 records.
        conn.send(&text_event("hi"));
        conn.send(&text_event("there"));
        phone.set_read_timeout(Some(wait)).unwrap();
        let mut parser = RecordParser::new();
        let mut texts = Vec::new();
        let mut buf = [0u8; 256];
        while texts.len() < 2 {
            let n = phone.read(&mut buf).unwrap();
            assert!(n > 0);
            parser.push(&buf[..n]);
            while let Some(r) = parser.next_record().unwrap() {
                assert_eq!(r.kind, KIND_INPUT);
                match decode_input(&r.payload).unwrap().event {
                    Some(input_event::Event::Text(t)) => texts.push(t.text),
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
        assert_eq!(texts, ["hi", "there"]);

        // Closing our end ends the reader and the phone sees end-of-file.
        conn.close();
        assert!(matches!(rx.recv_timeout(wait).unwrap(), Seen::Ended(_)));
        assert_eq!(phone.read(&mut buf).unwrap(), 0);
        conn.send(&text_event("ignored after close"));
    }

    #[test]
    fn phone_side_close_is_reported() {
        let (phone, desktop) = UnixStream::pair().unwrap();
        let (tx, rx) = channel();
        let _conn = MirrorConnection::open(OwnedFd::from(desktop), Recorder(tx)).unwrap();
        drop(phone);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Seen::Ended(ReadEnd::Eof)
        );
        assert!(end_text(&ReadEnd::Eof).contains("closed"));
        assert!(end_text(&ReadEnd::Io(std::io::ErrorKind::ConnectionReset)).contains("lost"));
    }
}
