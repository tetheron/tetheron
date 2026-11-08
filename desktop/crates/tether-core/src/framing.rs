// SPDX-License-Identifier: GPL-3.0-or-later
//! Length-prefixed `Envelope` framing: `u32` big-endian length (≤ 4 MiB)
//! followed by the protobuf bytes.

use bytes::BytesMut;
use prost::Message;
use tether_proto::v1::{envelope, Envelope};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::{Error, Result};

/// Maximum frame payload size.
pub const MAX_FRAME_LEN: u32 = 4 * 1024 * 1024;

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

/// Read one frame. Returns `Error::Io(UnexpectedEof)` on a clean close.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Envelope> {
    let len = reader.read_u32().await?;
    if len > MAX_FRAME_LEN {
        return Err(Error::FrameTooLarge(len));
    }
    let mut buf = BytesMut::zeroed(len as usize);
    reader.read_exact(&mut buf).await?;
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
    async fn eof_is_io_error() {
        let (a, mut b) = tokio::io::duplex(64);
        drop(a);
        assert!(matches!(read_frame(&mut b).await, Err(Error::Io(_))));
    }
}
