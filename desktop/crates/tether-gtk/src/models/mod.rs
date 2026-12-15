// SPDX-License-Identifier: GPL-3.0-or-later
//! GObject models the widgets bind to.

mod boxed;
mod call_log;
mod conversation;
mod device;
mod media_item;
mod notification;
pub mod notification_groups;
mod transfer;

pub use boxed::BoxedMessage;
pub use call_log::{reconcile_call_log, CallLogObject};
pub use conversation::ConversationObject;
pub use device::DeviceObject;
pub use media_item::MediaItemObject;
pub use notification::NotificationObject;
pub use transfer::TransferObject;
