// SPDX-License-Identifier: GPL-3.0-or-later
//! `GBoxed` wrappers so plain backend structs can travel through GObject signals.

use gtk::glib;

use crate::backend::Message;

/// A [`Message`] as a boxed GType (`message-added` signal parameter).
#[derive(Clone, Debug, PartialEq, Eq, glib::Boxed)]
#[boxed_type(name = "TetherBoxedMessage")]
pub struct BoxedMessage(pub Message);
