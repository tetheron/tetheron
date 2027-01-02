// SPDX-License-Identifier: GPL-3.0-or-later
//! zbus proxies for `org.tether.Daemon1` and `org.tether.Device1`
//! (see docs/reference/dbus-api.md).

use std::collections::HashMap;

use zbus::{OwnedObjectPath, OwnedVariant, Variant};

/// Bus name of the daemon (override with `TETHER_BUS_NAME` for debug instances).
pub const BUS_NAME: &str = "org.tether.Daemon";

/// `a{sv}` as returned by the daemon.
pub type Dict = HashMap<String, OwnedVariant>;

#[zbus::proxy(
    interface = "org.tether.Daemon1",
    default_service = "org.tether.Daemon",
    default_path = "/org/tether/Daemon"
)]
pub trait Daemon {
    #[zbus(property)]
    fn self_id(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn self_name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_self_name(&self, name: &str) -> zbus::Result<()>;
    #[zbus(property)]
    fn version(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn discoverable(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_discoverable(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn show_desktop_notifications(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_show_desktop_notifications(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn download_dir(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_download_dir(&self, dir: &str) -> zbus::Result<()>;
    #[zbus(property)]
    fn auto_accept_files(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_auto_accept_files(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn clipboard_sync(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn set_clipboard_sync(&self, mode: &str) -> zbus::Result<()>;
    #[zbus(property)]
    fn dnd_sync(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_dnd_sync(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn dnd_sync_desktop(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn update_check(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_update_check(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn update_available(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn update_url(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn update_checked_at(&self) -> zbus::Result<u64>;
    #[zbus(property)]
    fn install_kind(&self) -> zbus::Result<String>;
    fn check_for_updates(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn message_notifications(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_message_notifications(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn group_notifications_by_app(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_group_notifications_by_app(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn file_manager_entries(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_file_manager_entries(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn call_audio_on_pc(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_call_audio_on_pc(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn call_ringtone(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_call_ringtone(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn pause_media_on_call(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_pause_media_on_call(&self, on: bool) -> zbus::Result<()>;

    fn list_devices(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn start_discovery(&self) -> zbus::Result<()>;
    fn stop_discovery(&self) -> zbus::Result<()>;
    fn add_manual_address(&self, address: &str) -> zbus::Result<()>;
    #[zbus(property)]
    fn adb_state(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn adb_version(&self) -> zbus::Result<String>;
    fn start_adb_pairing(&self) -> zbus::Result<(String, String)>;
    fn pair_adb_with_code(&self, code: &str) -> zbus::Result<()>;
    fn cancel_adb_pairing(&self) -> zbus::Result<()>;
    #[zbus(property)]
    fn webcam_setup_state(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn webcam_setup_detail(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn webcam_device(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn webcam_persistent(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn webcam_owner(&self) -> zbus::Result<String>;
    fn set_up_webcam(&self, action: &str) -> zbus::Result<()>;
    fn refresh_webcam_setup(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn adb_pairing_changed(&self, stage: String, detail: String) -> zbus::Result<()>;
    fn generate_pairing_qr(&self) -> zbus::Result<String>;
    fn cancel_pairing_qr(&self) -> zbus::Result<()>;
    fn send_files_with_notification(&self, device: &str, paths: &[&str]) -> zbus::Result<String>;
    fn accept_file_offer(
        &self,
        device: &zbus::ObjectPath<'_>,
        transfer_id: &str,
        accept: bool,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    fn device_added(&self, path: OwnedObjectPath) -> zbus::Result<()>;
    #[zbus(signal)]
    fn device_removed(&self, path: OwnedObjectPath) -> zbus::Result<()>;
    #[zbus(signal)]
    fn qr_pairing_started(&self, path: OwnedObjectPath) -> zbus::Result<()>;
    #[zbus(signal)]
    fn file_offered(
        &self,
        device: OwnedObjectPath,
        transfer_id: String,
        files: Vec<(String, u64, String)>,
    ) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.tether.Device1",
    default_service = "org.tether.Daemon"
)]
pub trait Device {
    #[zbus(property)]
    fn id(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn kind(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn paired(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn connected(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn reachable(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn addresses(&self) -> zbus::Result<Vec<String>>;
    #[zbus(property)]
    fn pair_state(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn pairing_sas(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn battery_level(&self) -> zbus::Result<i32>;
    #[zbus(property)]
    fn battery_charging(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn model(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn manufacturer(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn os_version(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn capabilities(&self) -> zbus::Result<Vec<String>>;
    #[zbus(property)]
    fn last_seen(&self) -> zbus::Result<u64>;
    #[zbus(property)]
    fn held(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn dnd_filter(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn dnd_can_change(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn sims(&self) -> zbus::Result<Vec<(i32, String, String, u32, bool)>>;
    #[zbus(property)]
    fn wifi_ssid(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn wifi_level(&self) -> zbus::Result<i32>;
    #[zbus(property)]
    fn airplane_mode(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn ringing(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn last_clipboard(&self) -> zbus::Result<String>;

    fn request_pair(&self) -> zbus::Result<()>;
    fn confirm_pair(&self) -> zbus::Result<()>;
    fn reject_pair(&self) -> zbus::Result<()>;
    fn unpair(&self) -> zbus::Result<()>;
    fn connect(&self) -> zbus::Result<()>;
    fn disconnect(&self) -> zbus::Result<()>;
    fn get_notifications(&self) -> zbus::Result<Vec<Dict>>;
    fn activate_notification(&self, key: &str, index: i32, reply_text: &str) -> zbus::Result<()>;
    fn dismiss_notification(&self, key: &str) -> zbus::Result<()>;
    fn get_app_notification_settings(&self) -> zbus::Result<HashMap<String, bool>>;
    fn set_app_notifications_enabled(&self, package: &str, enabled: bool) -> zbus::Result<()>;

    fn get_conversations(&self, limit: u32, offset: u32) -> zbus::Result<Vec<Dict>>;
    fn get_messages(&self, thread_id: &str, before_ms: u64, limit: u32) -> zbus::Result<Vec<Dict>>;
    fn get_message(&self, message_id: &str) -> zbus::Result<Dict>;
    fn send_message(
        &self,
        addresses: &[&str],
        body: &str,
        sub_id: i32,
        attachment_paths: &[&str],
    ) -> zbus::Result<String>;
    fn mark_thread_read(&self, thread_id: &str) -> zbus::Result<()>;
    fn request_attachment(&self, part_id: &str) -> zbus::Result<String>;
    fn refresh_messages(&self) -> zbus::Result<()>;
    fn search_messages(&self, query: &str, limit: u32) -> zbus::Result<Vec<Dict>>;

    fn get_contacts(&self) -> zbus::Result<Vec<Dict>>;
    fn lookup_contact(&self, address: &str) -> zbus::Result<Dict>;
    fn refresh_contacts(&self) -> zbus::Result<()>;

    fn get_media_sessions(&self) -> zbus::Result<Vec<Dict>>;
    fn media_command(&self, session_id: &str, action: &str, position_ms: u64) -> zbus::Result<()>;
    fn get_volumes(&self) -> zbus::Result<Vec<(String, u32, u32, bool)>>;
    fn set_volume(&self, stream: &str, level: u32) -> zbus::Result<()>;

    fn set_dnd(&self, filter: &str) -> zbus::Result<()>;
    fn ring_phone(&self, start: bool) -> zbus::Result<()>;
    fn send_clipboard(&self, text: &str) -> zbus::Result<()>;

    fn send_files(&self, paths: &[&str]) -> zbus::Result<String>;
    fn cancel_transfer(&self, transfer_id: &str) -> zbus::Result<()>;
    fn get_transfers(&self) -> zbus::Result<Vec<Dict>>;

    fn get_media_items(
        &self,
        kind: &str,
        limit: u32,
        before_ms: u64,
        album: &str,
    ) -> zbus::Result<(Vec<Dict>, bool)>;
    fn request_thumbnail(&self, id: &str, max_px: u32) -> zbus::Result<String>;
    fn fetch_media(&self, id: &str) -> zbus::Result<String>;
    fn save_media(&self, ids: &[&str], directory: &str) -> zbus::Result<String>;
    fn cancel_media_save(&self, job: &str) -> zbus::Result<()>;
    fn get_media_save(&self, job: &str) -> zbus::Result<Dict>;
    fn delete_media(&self, ids: &[&str]) -> zbus::Result<String>;
    fn get_albums(&self) -> zbus::Result<Vec<String>>;

    #[zbus(property)]
    fn calls(&self) -> zbus::Result<Vec<Dict>>;
    #[zbus(property)]
    fn can_control_calls(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn can_dial(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn bt_address(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn bt_state(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn call_audio(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn missed_calls(&self) -> zbus::Result<u32>;
    fn answer_call(&self, call_id: &str) -> zbus::Result<()>;
    fn reject_call(&self, call_id: &str) -> zbus::Result<()>;
    fn hang_up_call(&self, call_id: &str) -> zbus::Result<()>;
    fn silence_call(&self, call_id: &str) -> zbus::Result<()>;
    fn dial(&self, number: &str, sub_id: i32) -> zbus::Result<String>;
    fn set_call_muted(&self, call_id: &str, muted: bool) -> zbus::Result<()>;
    fn set_call_audio(&self, call_id: &str, target: &str) -> zbus::Result<()>;
    fn get_call_log(&self, before_ms: u64, limit: u32) -> zbus::Result<Vec<Dict>>;
    fn mark_calls_seen(&self) -> zbus::Result<()>;
    fn pair_bluetooth(&self) -> zbus::Result<()>;
    fn connect_bluetooth(&self) -> zbus::Result<()>;
    fn disconnect_bluetooth(&self) -> zbus::Result<()>;

    #[zbus(property)]
    fn enhanced_state(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn enhanced_detail(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn enhanced_abilities(&self) -> zbus::Result<Vec<String>>;
    #[zbus(property)]
    fn adb_serial(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn adb_transport(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn can_rearm_adb(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn mirrors(&self) -> zbus::Result<Vec<Dict>>;
    fn set_up_enhanced(&self) -> zbus::Result<()>;
    fn restart_helper(&self) -> zbus::Result<()>;
    fn enable_wireless_debugging(&self) -> zbus::Result<()>;
    fn get_apps(&self) -> zbus::Result<Vec<Dict>>;
    fn start_app(&self, package: &str) -> zbus::Result<()>;
    #[zbus(property)]
    fn phone_audio(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_phone_audio(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn phone_audio_state(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn phone_audio_detail(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn webcam(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_webcam(&self, on: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn webcam_state(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn webcam_detail(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn webcam_info(&self) -> zbus::Result<Dict>;
    #[zbus(property)]
    fn cameras(&self) -> zbus::Result<Vec<Dict>>;
    #[zbus(property)]
    fn webcam_settings(&self) -> zbus::Result<Dict>;
    fn configure_webcam(&self, settings: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
    fn get_grants(&self) -> zbus::Result<Vec<(String, bool, String)>>;
    fn apply_grants(&self, items: &[&str]) -> zbus::Result<Vec<(String, bool, String)>>;

    #[zbus(signal)]
    fn notification_posted(&self, notification: Dict) -> zbus::Result<()>;
    #[zbus(signal)]
    fn notification_removed(&self, key: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn reply_requested(&self, key: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn pairing_finished(&self, success: bool, reason: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn conversations_changed(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn message_added(&self, message: Dict) -> zbus::Result<()>;
    #[zbus(signal)]
    fn message_removed(&self, message_id: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn message_send_result(
        &self,
        request_id: String,
        ok: bool,
        error: String,
        message_id: String,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    fn attachment_ready(&self, part_id: String, path: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn contacts_changed(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn media_sessions_changed(&self, sessions: Vec<Dict>) -> zbus::Result<()>;
    #[zbus(signal)]
    fn volumes_changed(&self, volumes: Vec<(String, u32, u32, bool)>) -> zbus::Result<()>;
    #[zbus(signal)]
    fn clipboard_received(&self, text: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn share_received(&self, text: String, url: String, open: bool) -> zbus::Result<()>;
    #[zbus(signal)]
    fn transfer_updated(&self, transfer: Dict) -> zbus::Result<()>;
    #[zbus(signal)]
    fn file_received(&self, path: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn media_items_changed(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn thumbnail_ready(&self, id: String, path: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn media_fetched(&self, request_id: String, id: String, path: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn media_fetch_failed(&self, request_id: String, id: String, error: String)
        -> zbus::Result<()>;
    #[zbus(signal)]
    fn media_save_progress(
        &self,
        job: String,
        done: u32,
        total: u32,
        failed: u32,
        bytes_done: u64,
        bytes_total: u64,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    fn media_save_item(
        &self,
        job: String,
        id: String,
        path: String,
        error: String,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    fn media_save_finished(
        &self,
        job: String,
        state: String,
        saved: u32,
        failed: u32,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    fn media_deleted(
        &self,
        request_id: String,
        deleted: Vec<String>,
        failed: Vec<String>,
        needs_confirmation: bool,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    fn call_state_changed(&self, calls: Vec<Dict>) -> zbus::Result<()>;
    #[zbus(signal)]
    fn call_command_failed(&self, request_id: String, error: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn incoming_call(&self, call: Dict) -> zbus::Result<()>;
    #[zbus(signal)]
    fn call_log_changed(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn bluetooth_pairing(&self, stage: String, detail: String) -> zbus::Result<()>;
}
