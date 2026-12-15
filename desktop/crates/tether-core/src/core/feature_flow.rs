// SPDX-License-Identifier: GPL-3.0-or-later
//! Milestone 2 frame handling that needs more than "emit an event", plus the
//! typed send helpers features use. Persistence and UI live in the daemon;
//! the core only gates on capabilities, applies hold semantics and publishes
//! typed events.

use std::sync::Arc;

use tether_proto::v1::envelope::Msg;
use tether_proto::v1::{self as pb};
use tracing::{info, warn};

use super::{Core, Inner, DISCONNECT_GRACE};
use crate::device::Event;
use crate::error::Result;
use crate::pairing::short_id;
use crate::session::SessionHandle;

/// `Clipboard.text` larger than this is dropped (docs/reference/protocol.md).
pub const CLIPBOARD_MAX_BYTES: usize = 1024 * 1024;

impl Inner {
    /// Publish a feature event (the frame was already capability- and
    /// pairing-checked by the session layer).
    pub(crate) fn emit_feature(&self, ev: Event) {
        self.lock().devices.emit(ev);
    }

    /// `Disconnect` from a paired peer: hold (ADR-0012). The peer closes the
    /// connection; we close it ourselves if it lingers.
    pub(crate) fn on_disconnect(self: &Arc<Self>, s: &Arc<SessionHandle>, d: pb::Disconnect) {
        let id = s.peer.device_id.clone();
        let reason = if d.reason.is_empty() {
            "user".to_string()
        } else {
            d.reason.clone()
        };
        {
            let mut st = self.lock();
            if let Some(rec) = st.devices.record_mut(&id) {
                rec.hold(d.hold_seconds, &reason);
            }
            info!(
                "{} ({}) disconnected on purpose (reason {reason}, hold {}s); holding",
                s.peer.name,
                short_id(&id),
                d.hold_seconds
            );
            st.devices.changed(&id);
            st.devices.emit(Event::PeerDisconnected {
                device_id: id,
                hold_seconds: d.hold_seconds,
                reason,
            });
        }
        let session = s.clone();
        tokio::spawn(async move {
            tokio::time::sleep(DISCONNECT_GRACE).await;
            if !session.is_closed() {
                session.close();
            }
        });
    }

    /// `Clipboard` from the peer: enforce the size cap, then publish.
    pub(crate) fn on_clipboard(&self, s: &Arc<SessionHandle>, c: pb::Clipboard) {
        if c.text.len() > CLIPBOARD_MAX_BYTES {
            warn!(
                "clipboard from {} exceeds 1 MiB ({} bytes); ignored",
                short_id(&s.peer.device_id),
                c.text.len()
            );
            return;
        }
        self.emit_feature(Event::ClipboardReceived {
            device_id: s.peer.device_id.clone(),
            clipboard: c,
        });
    }
}

/// Typed send helpers. Each fails with [`crate::Error::Unsupported`] when the
/// peer lacks the capability and [`crate::Error::NotConnected`] without a session.
impl Core {
    /// `ConversationsRequest{since_ms}` (`messages`).
    pub fn request_conversations(&self, id: &str, since_ms: u64) -> Result<()> {
        self.send(
            id,
            Msg::ConversationsRequest(pb::ConversationsRequest { since_ms }),
        )
    }

    /// `MessagesRequest` (`messages`).
    pub fn request_messages(&self, id: &str, req: pb::MessagesRequest) -> Result<()> {
        self.send(id, Msg::MessagesRequest(req))
    }

    /// `SendMessage` (`messages`). Attachments are sent afterwards with
    /// [`Core::send_stream`] (`ATTACHMENT`, `ref_id = request_id`).
    pub fn send_message(&self, id: &str, req: pb::SendMessage) -> Result<()> {
        self.send(id, Msg::SendMessage(req))
    }

    /// `AttachmentRequest` (`messages.mms`).
    pub fn request_attachment(&self, id: &str, request_id: &str, part_id: &str) -> Result<()> {
        self.send(
            id,
            Msg::AttachmentRequest(pb::AttachmentRequest {
                request_id: request_id.to_string(),
                part_id: part_id.to_string(),
            }),
        )
    }

    /// `ContactsRequest{known}` (`contacts`).
    pub fn request_contacts(&self, id: &str, known: Vec<pb::KnownContact>) -> Result<()> {
        self.send(id, Msg::ContactsRequest(pb::ContactsRequest { known }))
    }

    /// `MediaCommand` (`media`).
    pub fn media_command(
        &self,
        id: &str,
        session_id: &str,
        action: pb::MediaAction,
        position_ms: u64,
    ) -> Result<()> {
        self.send(
            id,
            Msg::MediaCommand(pb::MediaCommand {
                session_id: session_id.to_string(),
                action: action as i32,
                position_ms,
            }),
        )
    }

    /// `SetPhoneVolume` (`volume`).
    pub fn set_phone_volume(&self, id: &str, stream: pb::VolumeStream, level: u32) -> Result<()> {
        self.send(
            id,
            Msg::SetPhoneVolume(pb::SetPhoneVolume {
                stream: stream as i32,
                level,
            }),
        )
    }

    /// `SetDnd` (`dnd`).
    pub fn set_dnd(&self, id: &str, filter: pb::DndFilter) -> Result<()> {
        self.send(
            id,
            Msg::SetDnd(pb::SetDnd {
                filter: filter as i32,
            }),
        )
    }

    /// `RingPhone{start}` (`ring`).
    pub fn ring_phone(&self, id: &str, start: bool) -> Result<()> {
        self.send(id, Msg::RingPhone(pb::RingPhone { start }))
    }

    /// `Clipboard{text}` (`clipboard`); text over 1 MiB is rejected.
    pub fn send_clipboard(&self, id: &str, text: &str) -> Result<()> {
        if text.len() > CLIPBOARD_MAX_BYTES {
            return Err(crate::Error::Protocol(
                "clipboard text exceeds 1 MiB".into(),
            ));
        }
        self.send(
            id,
            Msg::Clipboard(pb::Clipboard {
                text: text.to_string(),
                ts_ms: crate::now_ms(),
            }),
        )
    }

    /// `FileOffer` (`files`).
    pub fn offer_files(&self, id: &str, transfer_id: &str, files: Vec<pb::FileMeta>) -> Result<()> {
        self.send(
            id,
            Msg::FileOffer(pb::FileOffer {
                transfer_id: transfer_id.to_string(),
                files,
            }),
        )
    }

    /// `FileAccept` (`files`).
    pub fn accept_files(
        &self,
        id: &str,
        transfer_id: &str,
        accepted: bool,
        reason: &str,
    ) -> Result<()> {
        self.send(
            id,
            Msg::FileAccept(pb::FileAccept {
                transfer_id: transfer_id.to_string(),
                accepted,
                reason: reason.to_string(),
            }),
        )
    }

    /// `MediaQuery` (`photos`).
    pub fn media_query(&self, id: &str, query: pb::MediaQuery) -> Result<()> {
        self.send(id, Msg::MediaQuery(query))
    }

    /// `ThumbnailRequest` (`photos`).
    pub fn request_thumbnail(&self, id: &str, media_id: &str, max_px: u32) -> Result<()> {
        self.send(
            id,
            Msg::ThumbnailRequest(pb::ThumbnailRequest {
                id: media_id.to_string(),
                max_px,
            }),
        )
    }

    /// `MediaFetch` (`photos`); the bytes arrive as a `MEDIA` stream with `ref_id = request_id`.
    pub fn media_fetch(&self, id: &str, request_id: &str, media_id: &str) -> Result<()> {
        self.send(
            id,
            Msg::MediaFetch(pb::MediaFetch {
                request_id: request_id.to_string(),
                id: media_id.to_string(),
            }),
        )
    }

    /// `MediaDelete` (`photos`).
    pub fn media_delete(&self, id: &str, request_id: &str, ids: Vec<String>) -> Result<()> {
        self.send(
            id,
            Msg::MediaDelete(pb::MediaDelete {
                request_id: request_id.to_string(),
                ids,
            }),
        )
    }
}
