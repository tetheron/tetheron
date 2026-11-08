// SPDX-License-Identifier: GPL-3.0-or-later
//! Mutable state shared by the core's tasks (guarded by one mutex).

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use crate::device::DeviceManager;
use crate::pairing::QrSecret;
use crate::session::SessionHandle;

/// Progress of one pairing attempt with one peer.
#[derive(Debug)]
pub(crate) struct PairingCtx {
    /// Session the pairing runs on.
    pub session_id: u64,
    pub our_nonce: [u8; 32],
    pub peer_nonce: Option<[u8; 32]>,
    pub initiated_by_us: bool,
    pub we_confirmed: bool,
    pub peer_confirmed: bool,
    pub sas: Option<String>,
    /// Secret from a scanned QR when we are the requester.
    pub qr_secret: Option<Vec<u8>>,
    /// Pairing is running on the QR fast path (no SAS prompt).
    pub via_qr: bool,
    pub started: Instant,
}

/// Everything behind the core's mutex.
pub(crate) struct State {
    pub name: String,
    pub discoverable: bool,
    pub devices: DeviceManager,
    pub sessions: HashMap<u64, Arc<SessionHandle>>,
    /// Active session per peer device id.
    pub by_device: HashMap<String, u64>,
    pub pairings: HashMap<String, PairingCtx>,
    pub qr: Option<QrSecret>,
    /// Devices currently being dialled.
    pub dialing: HashSet<String>,
    /// Addresses currently being dialled.
    pub dialing_addrs: HashSet<SocketAddr>,
    /// Blob hash → notifications waiting for it.
    pub pending_icons: HashMap<String, HashSet<(String, String)>>,
    /// (device, key) → blob hashes still outstanding.
    pub pending_notifs: HashMap<(String, String), HashSet<String>>,
    pub manual_addrs: Vec<SocketAddr>,
    /// Peers we unpaired while they were offline; they get an `Unpair` on next contact.
    pub pending_unpair: HashSet<String>,
    pub shutting_down: bool,
}

impl State {
    pub fn new(name: String, discoverable: bool) -> Self {
        Self {
            name,
            discoverable,
            devices: DeviceManager::new(512),
            sessions: HashMap::new(),
            by_device: HashMap::new(),
            pairings: HashMap::new(),
            qr: None,
            dialing: HashSet::new(),
            dialing_addrs: HashSet::new(),
            pending_icons: HashMap::new(),
            pending_notifs: HashMap::new(),
            manual_addrs: Vec::new(),
            pending_unpair: HashSet::new(),
            shutting_down: false,
        }
    }

    /// Live session for a device, if any.
    pub fn session_for(&self, device_id: &str) -> Option<Arc<SessionHandle>> {
        let sid = self.by_device.get(device_id)?;
        self.sessions.get(sid).filter(|s| !s.is_closed()).cloned()
    }
}
