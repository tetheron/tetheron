// SPDX-License-Identifier: GPL-3.0-or-later
//! Custom widgets.

mod apps_view;
pub mod avatar;
mod bt_status_row;
mod call_log_row;
mod calls_view;
mod composer;
mod conversation_view;
mod device_page;
mod device_row;
mod dialer;
mod file_provider;
mod files_view;
mod media_card;
mod message_bubble;
mod messages_view;
mod notification_row;
mod overview_page;
mod photo_tile;
mod photos_view;
mod qr_paintable;
mod thread_row;
mod transfer_row;
mod webcam_group;

pub use apps_view::AppsView;
pub use bt_status_row::BtStatusRow;
pub use call_log_row::CallLogRow;
pub use calls_view::CallsView;
pub use composer::Composer;
pub use conversation_view::ConversationView;
pub use device_page::{DevicePage, DeviceTab};
pub use device_row::DeviceRow;
pub use dialer::Dialer;
pub use file_provider::DeferredFileProvider;
pub use files_view::FilesView;
pub use media_card::MediaCard;
pub use message_bubble::{DaySeparator, MessageBubble};
pub use messages_view::MessagesView;
pub use notification_row::NotificationRow;
pub use overview_page::OverviewPage;
pub use photo_tile::PhotoTile;
pub use photos_view::PhotosView;
pub use qr_paintable::QrPaintable;
pub use thread_row::ThreadRow;
pub use transfer_row::TransferRow;
pub use webcam_group::WebcamGroup;
