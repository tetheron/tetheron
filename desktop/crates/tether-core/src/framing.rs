// SPDX-License-Identifier: GPL-3.0-or-later
//! Length-prefixed `Envelope` framing: `u32` big-endian length (≤ 4 MiB)
//! followed by the protobuf bytes.

use bytes::BytesMut;
use prost::Message;
use tether_proto::v1::{envelope, Envelope};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::{Error, Result};

/// Maximum frame payload size on a connection with a trusted (paired) peer.
pub const MAX_FRAME_LEN: u32 = 4 * 1024 * 1024;
/// Maximum frame payload size while the peer's certificate is not in the
/// trust store (docs/reference/protocol.md "Limits before pairing"). The
/// frames such a peer may send (`Hello`, `Ping`, `Pair*`, `StreamOpen`) are
/// far smaller.
pub const MAX_UNTRUSTED_FRAME_LEN: u32 = 64 * 1024;
/// A frame buffer starts at most this large and grows only as payload bytes
/// arrive, so a length prefix with nothing behind it reserves no more than
/// this, whatever it announces.
const READ_STEP: usize = 64 * 1024;

/// Per-connection outgoing sequence counter (starts at 1).
#[derive(Debug, Default)]
pub struct SeqCounter(u64);

impl SeqCounter {
    /// New counter; the first `advance()` returns 1.
    pub fn new() -> Self {
        Self(0)
    }
    /// Advance and return the next sequence number.
    pub fn advance(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }
    /// Last sequence number handed out (0 if none).
    pub fn last(&self) -> u64 {
        self.0
    }
}

/// Wrap a message in an `Envelope` with the given sequence number.
pub fn envelope(seq: u64, msg: envelope::Msg) -> Envelope {
    Envelope {
        seq,
        msg: Some(msg),
    }
}

/// Read one frame of at most [`MAX_FRAME_LEN`] bytes. Returns
/// `Error::Io(UnexpectedEof)` on a clean close.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Envelope> {
    read_frame_limited(reader, || MAX_FRAME_LEN).await
}

/// Read one frame whose payload may be at most `limit()` bytes. The limit is
/// asked for once the length prefix has arrived, so a session whose peer
/// became trusted while the read was parked uses the new limit. Nothing is
/// allocated for a frame over the limit, and the buffer of an accepted frame
/// grows with the bytes received (see `READ_STEP`).
pub async fn read_frame_limited<R, L>(reader: &mut R, limit: L) -> Result<Envelope>
where
    R: AsyncRead + Unpin,
    L: FnOnce() -> u32,
{
    let len = reader.read_u32().await?;
    if len > limit().min(MAX_FRAME_LEN) {
        return Err(Error::FrameTooLarge(len));
    }
    // `len` is at most 4 MiB here, so it fits a usize on every target.
    let len = len as usize;
    let mut buf = BytesMut::with_capacity(len.min(READ_STEP));
    while buf.len() < len {
        let filled = buf.len();
        let step = (len - filled).min(READ_STEP);
        buf.resize(filled + step, 0);
        reader.read_exact(&mut buf[filled..]).await?;
    }
    Ok(Envelope::decode(buf.freeze())?)
}

/// Write one frame and flush.
pub async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, env: &Envelope) -> Result<()> {
    let len = env.encoded_len();
    if len > MAX_FRAME_LEN as usize {
        return Err(Error::FrameTooLarge(len as u32));
    }
    let mut buf = Vec::with_capacity(4 + len);
    buf.extend_from_slice(&(len as u32).to_be_bytes());
    env.encode(&mut buf)
        .map_err(|e| Error::Protocol(format!("encode: {e}")))?;
    writer.write_all(&buf).await?;
    writer.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_proto::v1::Ping;

    #[tokio::test]
    async fn roundtrip() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        let mut seq = SeqCounter::new();
        let env = envelope(seq.advance(), envelope::Msg::Ping(Ping { ts_ms: 7 }));
        write_frame(&mut a, &env).await.unwrap();
        let got = read_frame(&mut b).await.unwrap();
        assert_eq!(got.seq, 1);
        assert_eq!(got, env);
    }

    #[tokio::test]
    async fn rejects_oversized() {
        let (mut a, mut b) = tokio::io::duplex(64);
        tokio::spawn(async move {
            let _ = a.write_all(&(MAX_FRAME_LEN + 1).to_be_bytes()).await;
        });
        assert!(matches!(
            read_frame(&mut b).await,
            Err(Error::FrameTooLarge(_))
        ));
    }

    #[tokio::test]
    async fn untrusted_limit_is_enforced() {
        let (mut a, mut b) = tokio::io::duplex(64);
        tokio::spawn(async move {
            let _ = a
                .write_all(&(MAX_UNTRUSTED_FRAME_LEN + 1).to_be_bytes())
                .await;
        });
        assert!(matches!(
            read_frame_limited(&mut b, || MAX_UNTRUSTED_FRAME_LEN).await,
            Err(Error::FrameTooLarge(n)) if n == MAX_UNTRUSTED_FRAME_LEN + 1
        ));
    }

    #[tokio::test]
    async fn limit_cannot_exceed_the_hard_maximum() {
        let (mut a, mut b) = tokio::io::duplex(64);
        tokio::spawn(async move {
            let _ = a.write_all(&(MAX_FRAME_LEN + 1).to_be_bytes()).await;
        });
        assert!(matches!(
            read_frame_limited(&mut b, || u32::MAX).await,
            Err(Error::FrameTooLarge(_))
        ));
    }

    /// Wraps a reader and records the largest buffer a single read was
    /// offered, which is the part of the frame buffer not yet filled.
    struct Recording<R> {
        inner: R,
        largest: usize,
    }

    impl<R: AsyncRead + Unpin> AsyncRead for Recording<R> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            self.largest = self.largest.max(buf.remaining());
            std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    #[tokio::test]
    async fn announced_length_is_not_allocated_up_front() {
        // A prefix announcing 4 MiB with only 10 bytes behind it: the read ends
        // in EOF and never held more than one step of buffer.
        let (mut a, b) = tokio::io::duplex(64);
        tokio::spawn(async move {
            let _ = a.write_all(&MAX_FRAME_LEN.to_be_bytes()).await;
            let _ = a.write_all(&[0u8; 10]).await;
        });
        let mut rec = Recording {
            inner: b,
            largest: 0,
        };
        assert!(matches!(
            read_frame(&mut rec).await,
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof
        ));
        assert!(rec.largest <= READ_STEP, "offered {} bytes", rec.largest);
    }

    #[tokio::test]
    async fn large_frame_arrives_in_steps() {
        use tether_proto::v1::Blob;
        let data: Vec<u8> = (0..(3 * READ_STEP + 1234))
            .map(|i| (i % 251) as u8)
            .collect();
        let env = envelope(
            1,
            envelope::Msg::Blob(Blob {
                hash: "h".into(),
                mime: "m".into(),
                data: data.clone(),
                not_found: false,
            }),
        );
        let (mut a, b) = tokio::io::duplex(4096);
        let sent = env.clone();
        tokio::spawn(async move {
            write_frame(&mut a, &sent).await.unwrap();
        });
        let mut rec = Recording {
            inner: b,
            largest: 0,
        };
        assert_eq!(read_frame(&mut rec).await.unwrap(), env);
        assert!(rec.largest <= READ_STEP, "offered {} bytes", rec.largest);
    }

    #[tokio::test]
    async fn eof_is_io_error() {
        let (a, mut b) = tokio::io::duplex(64);
        drop(a);
        assert!(matches!(read_frame(&mut b).await, Err(Error::Io(_))));
    }
}
