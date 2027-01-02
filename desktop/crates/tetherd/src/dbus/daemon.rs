// SPDX-License-Identifier: GPL-3.0-or-later
//! `/org/tether/Daemon` — `org.tether.Daemon1`.

use std::sync::Arc;

use tether_core::Core;
use zbus::object_server::SignalEmitter;
use zbus::{ObjectPath, OwnedObjectPath};

use super::{Registry, TetherError};
use crate::config::{ConfigStore, CLIPBOARD_MODES};
use crate::features::Features;
use crate::file_manager::FileManagerEntries;

/// Root interface implementation.
pub struct DaemonIface {
    core: Core,
    config: Arc<ConfigStore>,
    registry: Arc<Registry>,
    features: Arc<Features>,
    file_manager: Arc<FileManagerEntries>,
}

impl DaemonIface {
    /// New root object.
    pub fn new(
        core: Core,
        config: Arc<ConfigStore>,
        registry: Arc<Registry>,
        features: Arc<Features>,
        file_manager: Arc<FileManagerEntries>,
    ) -> Self {
        Self {
            core,
            config,
            registry,
            features,
            file_manager,
        }
    }
}

fn failed(e: impl std::fmt::Display) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(e.to_string())
}

/// Device id from `/org/tether/Devices/<id>`.
fn device_id_of(path: &ObjectPath<'_>) -> zbus::fdo::Result<String> {
    path.as_str()
        .strip_prefix("/org/tether/Devices/")
        .filter(|id| tether_core::pairing::is_device_id(id))
        .map(str::to_string)
        .ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("not a device path: {path}")))
}

#[zbus::interface(name = "org.tether.Daemon1")]
impl DaemonIface {
    #[zbus(property)]
    fn self_id(&self) -> String {
        self.core.self_id().to_string()
    }

    #[zbus(property)]
    fn self_name(&self) -> String {
        self.core.name()
    }

    #[zbus(property)]
    fn set_self_name(&mut self, name: String) -> zbus::fdo::Result<()> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(zbus::fdo::Error::InvalidArgs(
                "name must not be empty".into(),
            ));
        }
        self.core.set_name(&name);
        self.config.update(|c| c.name = name);
        Ok(())
    }

    #[zbus(property)]
    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    #[zbus(property)]
    fn discoverable(&self) -> bool {
        self.core.discoverable()
    }

    #[zbus(property)]
    fn set_discoverable(&mut self, on: bool) {
        self.core.set_discoverable(on);
        self.config.update(|c| c.discoverable = on);
    }

    #[zbus(property)]
    fn show_desktop_notifications(&self) -> bool {
        self.config.get().show_desktop_notifications
    }

    #[zbus(property)]
    fn set_show_desktop_notifications(&mut self, on: bool) {
        self.config.update(|c| c.show_desktop_notifications = on);
    }

    /// Where received files land (resolved; default `~/Downloads/Tether`).
    #[zbus(property)]
    fn download_dir(&self) -> String {
        self.config
            .get()
            .download_dir()
            .to_string_lossy()
            .into_owned()
    }

    #[zbus(property)]
    fn set_download_dir(&mut self, dir: String) -> zbus::fdo::Result<()> {
        let dir = dir.trim().to_string();
        if !dir.is_empty() && !dir.starts_with('/') && !dir.starts_with("~/") {
            return Err(zbus::fdo::Error::InvalidArgs(
                "DownloadDir must be an absolute path (or empty for the default)".into(),
            ));
        }
        self.config.update(|c| c.download_dir = dir);
        Ok(())
    }

    /// Accept `FileOffer`s from paired devices without asking.
    #[zbus(property)]
    fn auto_accept_files(&self) -> bool {
        self.config.get().auto_accept_files
    }

    #[zbus(property)]
    fn set_auto_accept_files(&mut self, on: bool) {
        self.config.update(|c| c.auto_accept_files = on);
    }

    /// `off` / `to_phone` / `from_phone` / `both`.
    #[zbus(property)]
    fn clipboard_sync(&self) -> String {
        self.config.get().clipboard_sync
    }

    #[zbus(property)]
    fn set_clipboard_sync(&mut self, mode: String) -> zbus::fdo::Result<()> {
        if !CLIPBOARD_MODES.contains(&mode.as_str()) {
            return Err(zbus::fdo::Error::InvalidArgs(format!(
                "ClipboardSync must be one of {}",
                CLIPBOARD_MODES.join(", ")
            )));
        }
        self.config.update(|c| c.clipboard_sync = mode);
        // The shell helper watches the phone's clipboard only while needed.
        self.features.enhance_clipboard_refresh_all();
        Ok(())
    }

    /// Copy a change of do not disturb between the desktop and the phones.
    #[zbus(property)]
    fn dnd_sync(&self) -> bool {
        self.config.get().dnd_sync
    }

    #[zbus(property)]
    fn set_dnd_sync(&mut self, on: bool) {
        self.config.update(|c| c.dnd_sync = on);
        self.features.dnd_sync_set_enabled(on);
    }

    /// The desktop whose do-not-disturb switch `DndSync` uses: `gnome`,
    /// `cinnamon`, `plasma`, `xfce`, or empty when there is none we know.
    #[zbus(property)]
    async fn dnd_sync_desktop(&self) -> String {
        self.features.dnd_sync_desktop().await.to_string()
    }

    /// Ask GitHub once a day whether a newer release exists (ADR-0023).
    #[zbus(property)]
    fn update_check(&self) -> bool {
        self.config.get().update_check
    }

    #[zbus(property)]
    fn set_update_check(&mut self, on: bool) {
        self.config.update(|c| c.update_check = on);
        self.features.update_set_enabled(on);
    }

    /// Version of a release newer than this daemon, or empty.
    #[zbus(property)]
    fn update_available(&self) -> String {
        self.features.update_available().0
    }

    /// Page of that release, or empty.
    #[zbus(property)]
    fn update_url(&self) -> String {
        self.features.update_available().1
    }

    /// Unix seconds of the last update check that succeeded, 0 = never.
    #[zbus(property)]
    fn update_checked_at(&self) -> u64 {
        self.features.update_checked_at()
    }

    /// How this daemon was installed: `appimage`, `deb`, `tarball` or
    /// `other`.
    #[zbus(property)]
    fn install_kind(&self) -> String {
        crate::features::update::install_kind().to_string()
    }

    /// Post a desktop notification for new incoming messages.
    #[zbus(property)]
    fn message_notifications(&self) -> bool {
        self.config.get().message_notifications
    }

    #[zbus(property)]
    fn set_message_notifications(&mut self, on: bool) {
        self.config.update(|c| c.message_notifications = on);
    }

    /// Show the notifications of one phone app as one desktop notification.
    #[zbus(property)]
    fn group_notifications_by_app(&self) -> bool {
        self.config.get().group_notifications_by_app
    }

    #[zbus(property)]
    fn set_group_notifications_by_app(&mut self, on: bool) {
        self.config.update(|c| c.group_notifications_by_app = on);
    }

    /// Keep a "Send to <phone> using Tetheron" entry in the file manager's
    /// right-click menu for each paired phone.
    #[zbus(property)]
    fn file_manager_entries(&self) -> bool {
        self.config.get().file_manager_entries
    }

    /// Off removes the entries at once.
    #[zbus(property)]
    fn set_file_manager_entries(&mut self, on: bool) {
        self.config.update(|c| c.file_manager_entries = on);
        self.file_manager
            .sync(on, &super::paired_phones(&self.core), true);
    }

    /// Route call audio to the PC automatically when a call connects (needs `BtState = connected`).
    #[zbus(property)]
    fn call_audio_on_pc(&self) -> bool {
        self.config.get().call_audio_on_pc
    }

    #[zbus(property)]
    fn set_call_audio_on_pc(&mut self, on: bool) {
        self.config.update(|c| c.call_audio_on_pc = on);
    }

    /// Play a ringtone on the PC for incoming calls.
    #[zbus(property)]
    fn call_ringtone(&self) -> bool {
        self.config.get().call_ringtone
    }

    #[zbus(property)]
    async fn set_call_ringtone(&mut self, on: bool) {
        self.config.update(|c| c.call_ringtone = on);
        self.features.refresh_call_mode().await;
    }

    /// Pause desktop MPRIS players while ringing/in call.
    #[zbus(property)]
    fn pause_media_on_call(&self) -> bool {
        self.config.get().pause_media_on_call
    }

    #[zbus(property)]
    async fn set_pause_media_on_call(&mut self, on: bool) {
        self.config.update(|c| c.pause_media_on_call = on);
        self.features.refresh_call_mode().await;
    }

    /// All known devices (paired, connected or merely discovered).
    fn list_devices(&self) -> Vec<OwnedObjectPath> {
        self.registry.paths()
    }

    /// Burst UDP beacons for a few seconds.
    fn start_discovery(&self) {
        self.core.start_discovery();
    }

    /// Ask GitHub now whether a newer release exists. Returns its version,
    /// or "" when this daemon is the latest. Fails when `UpdateCheck` is off
    /// or GitHub cannot be reached.
    async fn check_for_updates(&self) -> zbus::fdo::Result<String> {
        self.features
            .update_check_now()
            .await
            .map_err(|e| failed(format!("{e:#}")))
    }

    /// End a beacon burst.
    fn stop_discovery(&self) {
        self.core.stop_discovery();
    }

    /// `host` or `host:port`; dials immediately and remembers the address.
    async fn add_manual_address(&self, address: String) -> zbus::fdo::Result<()> {
        self.core
            .add_manual_address(&address)
            .await
            .map_err(failed)?;
        self.config.update(|c| {
            if !c.manual_addresses.contains(&address) {
                c.manual_addresses.push(address);
            }
        });
        Ok(())
    }

    /// New `tether://pair?...` URI valid for 5 minutes; invalidates the previous one.
    fn generate_pairing_qr(&self) -> String {
        self.core.generate_pairing_qr()
    }

    /// Invalidate the current QR secret.
    fn cancel_pairing_qr(&self) {
        self.core.cancel_pairing_qr();
    }

    /// Answer a `FileOffered` signal (only needed while `AutoAcceptFiles` is false).
    async fn accept_file_offer(
        &self,
        device: ObjectPath<'_>,
        transfer_id: String,
        accept: bool,
    ) -> zbus::fdo::Result<()> {
        let id = device_id_of(&device)?;
        let st = self.features.device(&id).map_err(failed)?;
        self.features
            .accept_incoming(&st, &transfer_id, accept)
            .await
            .map_err(failed)
    }

    /// `SendFiles` for a caller without a window, such as an entry of the
    /// file manager's menu: the daemon also shows a desktop notification
    /// when nothing can be sent and when the transfer ends. `device` is a
    /// device id. Folders among `paths` are left out. Returns the transfer id.
    async fn send_files_with_notification(
        &self,
        device: String,
        paths: Vec<String>,
    ) -> zbus::fdo::Result<String> {
        self.features
            .send_files_with_notification(&device, paths)
            .await
            .map_err(failed)
    }

    // ----- enhanced tier (M4) ------------------------------------------------

    /// `missing` (no adb binary), `too_old` (< 34.0.0), `ready`.
    #[zbus(property)]
    fn adb_state(&self) -> String {
        self.features.enhance.adb_state().to_string()
    }

    /// e.g. `34.0.4`; empty when missing.
    #[zbus(property)]
    fn adb_version(&self) -> String {
        self.features.enhance.adb_version()
    }

    /// Begin Wireless debugging pairing: the QR payload
    /// (`WIFI:T:ADB;S:…;P:…;;`) and its service name. Progress in
    /// `AdbPairingChanged`.
    fn start_adb_pairing(&self) -> Result<(String, String), TetherError> {
        Ok(self.features.start_adb_pairing()?)
    }

    /// Pair with the 6-digit code against the pairing service the phone
    /// currently advertises.
    fn pair_adb_with_code(&self, code: String) -> Result<(), TetherError> {
        Ok(self.features.pair_adb_with_code(&code)?)
    }

    /// Stop the pairing in progress.
    async fn cancel_adb_pairing(&self) {
        self.features.cancel_adb_pairing().await;
    }

    // ----- phone as webcam (M4.3) -------------------------------------------

    /// `unsupported` / `not_installed` / `not_loaded` / `no_device` / `ready`.
    #[zbus(property)]
    fn webcam_setup_state(&self) -> String {
        self.features.webcam.status().state.to_string()
    }

    /// Reason or next step (install command, Secure Boot, last set-up error).
    #[zbus(property)]
    fn webcam_setup_detail(&self) -> String {
        self.features.webcam.status().detail
    }

    /// Device node in use, e.g. `/dev/video42`; empty unless `ready`.
    #[zbus(property)]
    fn webcam_device(&self) -> String {
        self.features.webcam.status().device
    }

    /// The load-at-boot files written by `persist` exist.
    #[zbus(property)]
    fn webcam_persistent(&self) -> bool {
        self.features.webcam.status().persistent
    }

    /// Device id of the phone whose `Webcam` switch is on, or empty.
    #[zbus(property)]
    fn webcam_owner(&self) -> String {
        self.features.webcam_owner()
    }

    /// `load`, `persist` or `remove`: run the set-up script through
    /// `pkexec`; returns when it has finished.
    async fn set_up_webcam(&self, action: String) -> Result<(), TetherError> {
        Ok(self.features.set_up_webcam(&action).await?)
    }

    /// Read the state of the virtual camera again.
    async fn refresh_webcam_setup(&self) {
        self.features.webcam_refresh_setup().await;
    }

    /// `stage` ∈ `waiting|pairing|connecting|linking|done|failed`.
    #[zbus(signal)]
    pub async fn adb_pairing_changed(
        emitter: &SignalEmitter<'_>,
        stage: String,
        detail: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn device_added(emitter: &SignalEmitter<'_>, path: ObjectPath<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn device_removed(emitter: &SignalEmitter<'_>, path: ObjectPath<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn qr_pairing_started(
        emitter: &SignalEmitter<'_>,
        path: ObjectPath<'_>,
    ) -> zbus::Result<()>;

    /// A phone offers files and `AutoAcceptFiles` is off; `files` = `(name, size, mime)`.
    #[zbus(signal)]
    async fn file_offered(
        emitter: &SignalEmitter<'_>,
        device: ObjectPath<'_>,
        transfer_id: String,
        files: Vec<(String, u64, String)>,
    ) -> zbus::Result<()>;
}
