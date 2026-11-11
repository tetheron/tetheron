// SPDX-License-Identifier: GPL-3.0-or-later
//! GObject models the widgets bind to.

mod boxed;
mod conversation;
mod device;
mod media_item;
mod notification;
mod transfer;

pub use boxed::BoxedMessage;
pub use conversation::ConversationObject;
pub use device::DeviceObject;
pub use media_item::MediaItemObject;
pub use notification::NotificationObject;
pub use transfer::TransferObject;
