// SPDX-License-Identifier: GPL-3.0-or-later
//! Low-battery alerting: once per discharge cycle when level ≤ 15 % and not charging.

use std::collections::HashSet;

use tether_core::Device;

/// Threshold (inclusive) for the alert.
pub const LOW_LEVEL: u32 = 15;

/// Tracks which devices have already been alerted in the current discharge cycle.
#[derive(Default)]
pub struct LowBatteryWatcher {
    alerted: HashSet<String>,
}

impl LowBatteryWatcher {
    /// Returns the level to alert about if an alert is due for this snapshot.
    pub fn check(&mut self, dev: &Device) -> Option<u32> {
        let b = dev.battery?;
        if b.charging {
            self.alerted.remove(&dev.id);
            return None;
        }
        if b.level <= LOW_LEVEL && !self.alerted.contains(&dev.id) {
            self.alerted.insert(dev.id.clone());
            return Some(b.level);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_core::{BatteryState, DeviceKind, PairState};

    fn dev(level: u32, charging: bool) -> Device {
        Device {
            id: "ab".repeat(32),
            name: "P".into(),
            kind: DeviceKind::Phone,
            paired: true,
            connected: true,
            reachable: true,
            addrs: vec![],
            battery: Some(BatteryState {
                level,
                charging,
                low: false,
            }),
            info: None,
            capabilities: vec![],
            last_seen: 0,
            pair_state: PairState::Paired,
            sas: None,
            held: false,
        }
    }

    #[test]
    fn alerts_once_per_cycle() {
        let mut w = LowBatteryWatcher::default();
        assert_eq!(w.check(&dev(50, false)), None);
        assert_eq!(w.check(&dev(15, false)), Some(15));
        assert_eq!(w.check(&dev(10, false)), None);
        assert_eq!(w.check(&dev(12, true)), None);
        assert_eq!(w.check(&dev(9, false)), Some(9));
    }
}
