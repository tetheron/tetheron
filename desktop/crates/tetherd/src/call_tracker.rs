// SPDX-License-Identifier: GPL-3.0-or-later
//! Pure call state machine: turns successive `CallState` snapshots of one
//! phone into transitions the daemon reacts to (incoming banner and
//! notification, ringtone, media pause, missed-call notification, audio
//! routing). A call is *missed* when an incoming call goes from ringing to
//! ended (or disappears) without ever being active and was not rejected
//! from this desktop.

use std::collections::{HashMap, HashSet};

use tether_proto::v1::{self as pb};

/// What changed between two snapshots.
#[derive(Clone, Debug, PartialEq)]
pub enum Transition {
    /// A new incoming call is ringing (emit `IncomingCall` once).
    Incoming(pb::Call),
    /// A call left the ringing state (answered, rejected, ended).
    RingingStopped(String),
    /// A call became active for the first time.
    Active(pb::Call),
    /// A call ended.
    Ended {
        /// Last known state of the call.
        call: pb::Call,
        /// Incoming, never active, not rejected here.
        missed: bool,
    },
}

#[derive(Clone, Debug)]
struct Tracked {
    call: pb::Call,
    was_active: bool,
}

/// Per-phone call tracker.
#[derive(Debug, Default)]
pub struct CallTracker {
    calls: HashMap<String, Tracked>,
    rejected_here: HashSet<String>,
}

fn is(c: &pb::Call, s: pb::CallStatus) -> bool {
    c.status == s as i32
}

impl CallTracker {
    /// Remember that the user rejected `call_id` on this desktop (so its end
    /// is not reported as missed).
    pub fn mark_rejected(&mut self, call_id: &str) {
        self.rejected_here.insert(call_id.to_string());
    }

    /// Apply a full `CallState.calls` snapshot.
    pub fn update(&mut self, calls: &[pb::Call]) -> Vec<Transition> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for c in calls {
            if c.id.is_empty() {
                continue;
            }
            seen.insert(c.id.clone());
            let prev = self.calls.get(&c.id).cloned();
            let was_ringing = prev
                .as_ref()
                .is_some_and(|p| is(&p.call, pb::CallStatus::Ringing));
            let was_active = prev.as_ref().is_some_and(|p| p.was_active);
            let ringing = is(c, pb::CallStatus::Ringing);
            if prev.is_none() && ringing {
                out.push(Transition::Incoming(c.clone()));
            }
            if was_ringing && !ringing {
                out.push(Transition::RingingStopped(c.id.clone()));
            }
            let active_now = is(c, pb::CallStatus::Active) || is(c, pb::CallStatus::Holding);
            if active_now && !was_active {
                out.push(Transition::Active(c.clone()));
            }
            if is(c, pb::CallStatus::Ended) {
                // An ENDED call we never saw (connected mid-call) is ignored.
                if prev.is_some() {
                    let missed = self.is_missed(c, was_active || active_now);
                    out.push(Transition::Ended {
                        call: c.clone(),
                        missed,
                    });
                }
                self.calls.remove(&c.id);
                self.rejected_here.remove(&c.id);
                continue;
            }
            self.calls.insert(
                c.id.clone(),
                Tracked {
                    call: c.clone(),
                    was_active: was_active || active_now,
                },
            );
        }
        // Calls that vanished without an ENDED frame.
        let gone: Vec<String> = self
            .calls
            .keys()
            .filter(|id| !seen.contains(*id))
            .cloned()
            .collect();
        for id in gone {
            if let Some(t) = self.calls.remove(&id) {
                if is(&t.call, pb::CallStatus::Ringing) {
                    out.push(Transition::RingingStopped(id.clone()));
                }
                let missed = self.is_missed(&t.call, t.was_active);
                let mut call = t.call;
                call.status = pb::CallStatus::Ended as i32;
                out.push(Transition::Ended { call, missed });
            }
            self.rejected_here.remove(&id);
        }
        out
    }

    fn is_missed(&self, c: &pb::Call, was_active: bool) -> bool {
        c.direction == pb::CallDirection::Incoming as i32
            && !was_active
            && !self.rejected_here.contains(&c.id)
    }

    /// The phone disconnected: every call ends, none counts as missed (we do
    /// not know how it ended; the call log will tell).
    pub fn reset(&mut self) -> Vec<Transition> {
        let mut out = Vec::new();
        for (id, t) in self.calls.drain() {
            if is(&t.call, pb::CallStatus::Ringing) {
                out.push(Transition::RingingStopped(id));
            }
            let mut call = t.call;
            call.status = pb::CallStatus::Ended as i32;
            out.push(Transition::Ended {
                call,
                missed: false,
            });
        }
        self.rejected_here.clear();
        out
    }

    /// Some call is ringing.
    pub fn any_ringing(&self) -> bool {
        self.calls
            .values()
            .any(|t| is(&t.call, pb::CallStatus::Ringing))
    }

    /// Some call is in progress (ringing, dialing, active or holding).
    pub fn any_call(&self) -> bool {
        !self.calls.is_empty()
    }

    /// Some call is connected (active or holding) or being dialled.
    pub fn any_connected(&self) -> bool {
        self.calls.values().any(|t| {
            is(&t.call, pb::CallStatus::Active)
                || is(&t.call, pb::CallStatus::Holding)
                || is(&t.call, pb::CallStatus::Dialing)
        })
    }
}

/// What the desktop should be doing given every phone's call state: one
/// ringtone and one media pause for the whole desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesktopCallMode {
    /// Play the ringtone.
    pub ringtone: bool,
    /// Keep other media players paused.
    pub pause_media: bool,
}

impl DesktopCallMode {
    /// Derive from the per-phone trackers and the daemon settings.
    pub fn derive<'a>(
        trackers: impl IntoIterator<Item = (&'a CallTracker, bool)>,
        ringtone_enabled: bool,
        pause_enabled: bool,
    ) -> Self {
        let mut ringing = false;
        let mut any = false;
        for (t, silenced) in trackers {
            ringing |= t.any_ringing() && !silenced;
            any |= t.any_call();
        }
        Self {
            ringtone: ringing && ringtone_enabled,
            pause_media: any && pause_enabled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, s: pb::CallStatus, d: pb::CallDirection) -> pb::Call {
        pb::Call {
            id: id.into(),
            number: "+15550102000".into(),
            status: s as i32,
            direction: d as i32,
            ..Default::default()
        }
    }
    use pb::CallDirection::{Incoming as In, Outgoing as Out};
    use pb::CallStatus::*;

    #[test]
    fn ringing_active_ended_is_not_missed() {
        let mut t = CallTracker::default();
        let tr = t.update(&[call("1", Ringing, In)]);
        assert!(matches!(&tr[..], [Transition::Incoming(c)] if c.id == "1"));
        assert!(t.any_ringing() && t.any_call());
        // Duplicate snapshot: nothing new.
        assert!(t.update(&[call("1", Ringing, In)]).is_empty());
        let tr = t.update(&[call("1", Active, In)]);
        assert_eq!(tr.len(), 2);
        assert_eq!(tr[0], Transition::RingingStopped("1".into()));
        assert!(matches!(&tr[1], Transition::Active(c) if c.id == "1"));
        assert!(!t.any_ringing() && t.any_connected());
        let tr = t.update(&[call("1", Ended, In)]);
        assert!(matches!(&tr[..], [Transition::Ended { missed: false, .. }]));
        assert!(!t.any_call());
        // The ENDED call is omitted afterwards.
        assert!(t.update(&[]).is_empty());
    }

    #[test]
    fn ringing_then_ended_is_missed() {
        let mut t = CallTracker::default();
        t.update(&[call("1", Ringing, In)]);
        let tr = t.update(&[call("1", Ended, In)]);
        assert_eq!(tr[0], Transition::RingingStopped("1".into()));
        assert!(matches!(&tr[1], Transition::Ended { missed: true, call } if call.id == "1"));
    }

    #[test]
    fn vanished_ringing_call_is_missed() {
        let mut t = CallTracker::default();
        t.update(&[call("1", Ringing, In)]);
        let tr = t.update(&[]);
        assert_eq!(tr[0], Transition::RingingStopped("1".into()));
        assert!(matches!(&tr[1], Transition::Ended { missed: true, call }
            if call.status == Ended as i32));
    }

    #[test]
    fn rejected_here_is_not_missed() {
        let mut t = CallTracker::default();
        t.update(&[call("1", Ringing, In)]);
        t.mark_rejected("1");
        let tr = t.update(&[call("1", Ended, In)]);
        assert!(matches!(&tr[1], Transition::Ended { missed: false, .. }));
    }

    #[test]
    fn outgoing_never_missed_and_never_incoming() {
        let mut t = CallTracker::default();
        let tr = t.update(&[call("2", Dialing, Out)]);
        assert!(tr.is_empty());
        assert!(t.any_connected());
        let tr = t.update(&[call("2", Ended, Out)]);
        assert!(matches!(&tr[..], [Transition::Ended { missed: false, .. }]));
    }

    #[test]
    fn waiting_call_while_active() {
        let mut t = CallTracker::default();
        t.update(&[call("1", Active, In)]);
        let tr = t.update(&[call("1", Active, In), call("2", Ringing, In)]);
        assert!(matches!(&tr[..], [Transition::Incoming(c)] if c.id == "2"));
        let tr = t.update(&[call("1", Holding, In), call("2", Active, In)]);
        assert_eq!(tr[0], Transition::RingingStopped("2".into()));
        assert!(matches!(&tr[1], Transition::Active(c) if c.id == "2"));
        assert_eq!(tr.len(), 2, "holding after active is not a new activation");
    }

    #[test]
    fn reset_on_disconnect() {
        let mut t = CallTracker::default();
        t.update(&[call("1", Ringing, In)]);
        let tr = t.reset();
        assert_eq!(tr[0], Transition::RingingStopped("1".into()));
        assert!(matches!(&tr[1], Transition::Ended { missed: false, .. }));
        assert!(!t.any_call());
    }

    #[test]
    fn desktop_mode_ringtone_and_pause() {
        let mut ringing = CallTracker::default();
        ringing.update(&[call("1", Ringing, In)]);
        let mut active = CallTracker::default();
        active.update(&[call("2", Active, Out)]);
        let idle = CallTracker::default();

        let m = DesktopCallMode::derive([(&ringing, false), (&idle, false)], true, true);
        assert_eq!(
            m,
            DesktopCallMode {
                ringtone: true,
                pause_media: true
            }
        );
        // Silenced on the phone or disabled in settings: no ringtone.
        let m = DesktopCallMode::derive([(&ringing, true)], true, true);
        assert!(!m.ringtone && m.pause_media);
        let m = DesktopCallMode::derive([(&ringing, false)], false, false);
        assert_eq!(m, DesktopCallMode::default());
        // Active call: media stays paused, no ringtone.
        let m = DesktopCallMode::derive([(&active, false)], true, true);
        assert!(!m.ringtone && m.pause_media);
        let m = DesktopCallMode::derive([(&idle, false)], true, true);
        assert_eq!(m, DesktopCallMode::default());
    }
}
