// SPDX-License-Identifier: GPL-3.0-or-later
//! The mock's code pairing, in the order of ADR-0020 and as the daemon
//! reports it: a request from the other device changes nothing until its
//! reveal has arrived; then `PairState` becomes `requested_by_peer` together
//! with the code. There is never a request without a code.

use std::time::Duration;

use super::MockBackend;
use crate::backend::{BackendEvent, PairState, Result};

/// The code of a pairing the other device started.
pub(super) const PEER_SAS: &str = "754516";
/// The code of a pairing started here.
pub(super) const OUR_SAS: &str = "246492";
/// Time between the other device's request and its reveal in the mock.
pub(super) const REVEAL_DELAY: Duration = Duration::from_millis(1800);
/// Time until the other device answers a request from here.
pub(super) const ANSWER_DELAY: Duration = Duration::from_millis(1500);

/// `TETHER_MOCK_PAIR_FAIL=<reason>`: a pairing started here ends with
/// `PairingFinished(false, <reason>)` (`upgrade`, `rate`, `busy`, …).
pub(super) fn scripted_failure() -> Option<String> {
    std::env::var("TETHER_MOCK_PAIR_FAIL")
        .ok()
        .filter(|r| !r.is_empty())
}

impl MockBackend {
    /// The other device asks to pair: nothing shows until its reveal has
    /// arrived after `reveal_after`; then `requested_by_peer` with the code.
    pub(super) async fn peer_requests_pair(&self, device_id: &str, reveal_after: Duration) {
        let me = self.clone();
        let id = device_id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(reveal_after).await;
            {
                let mut st = me.state.lock().await;
                let Ok(d) = st.device_mut(&id) else {
                    return;
                };
                // Paired or pairing by other means while the reveal was on
                // its way.
                if d.pair_state != PairState::None || d.paired {
                    return;
                }
                d.pair_state = PairState::RequestedByPeer;
                d.pairing_sas = PEER_SAS.into();
            }
            me.emit_device(&id).await;
        });
    }

    /// `RequestPair`: the other device answers after `answer_after` with the
    /// code, or the pairing fails with `fail`.
    pub(super) async fn request_pair_scripted(
        &self,
        device_id: &str,
        answer_after: Duration,
        fail: Option<String>,
    ) -> Result<()> {
        {
            let mut st = self.state.lock().await;
            let d = st.device_mut(device_id)?;
            d.pair_state = PairState::RequestedByUs;
            d.pairing_sas.clear();
        }
        self.emit_device(device_id).await;
        let me = self.clone();
        let id = device_id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(answer_after).await;
            {
                let mut st = me.state.lock().await;
                let Ok(d) = st.device_mut(&id) else {
                    return;
                };
                if d.pair_state != PairState::RequestedByUs {
                    return;
                }
                if fail.is_some() {
                    d.pair_state = PairState::None;
                } else {
                    d.pair_state = PairState::Confirming;
                    d.pairing_sas = OUR_SAS.into();
                }
            }
            me.emit_device(&id).await;
            if let Some(reason) = fail {
                me.emit(BackendEvent::PairingFinished {
                    device_id: id,
                    success: false,
                    reason,
                })
                .await;
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::TABLET_ID;
    use super::*;
    use std::sync::Arc;

    use crate::backend::pairing::{pair_view, pairing_failure, PairView};
    use crate::backend::{Backend, DeviceSnapshot, EventReceiver};

    fn backend() -> (Arc<MockBackend>, EventReceiver) {
        let (tx, rx) = async_channel::unbounded();
        (MockBackend::new(tx), rx)
    }

    async fn tablet(b: &MockBackend) -> DeviceSnapshot {
        b.list_devices()
            .await
            .unwrap()
            .into_iter()
            .find(|d| d.id == TABLET_ID)
            .unwrap()
    }

    /// The next `PairingFinished` for the tablet.
    async fn finished(rx: &EventReceiver) -> (bool, String) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await else {
                break;
            };
            if let BackendEvent::PairingFinished {
                device_id,
                success,
                reason,
            } = ev
            {
                assert_eq!(device_id, TABLET_ID);
                return (success, reason);
            }
        }
        panic!("no PairingFinished");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn peer_request_shows_nothing_before_the_reveal_then_the_digits() {
        let (b, _rx) = backend();
        b.peer_requests_pair(TABLET_ID, Duration::from_millis(300))
            .await;
        let d = tablet(&b).await;
        assert_eq!(d.pair_state, PairState::None, "no prompt before the reveal");
        assert_eq!(d.pairing_sas, "");
        assert_eq!(pair_view(d.pair_state, &d.pairing_sas), PairView::Idle);

        tokio::time::sleep(Duration::from_millis(700)).await;
        let d = tablet(&b).await;
        assert_eq!(d.pair_state, PairState::RequestedByPeer);
        assert_eq!(
            pair_view(d.pair_state, &d.pairing_sas),
            PairView::Compare {
                sas: PEER_SAS.into(),
                requested_by_peer: true
            }
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rejecting_the_request_ends_it_with_the_reason_user() {
        let (b, rx) = backend();
        b.peer_requests_pair(TABLET_ID, Duration::from_millis(100))
            .await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(tablet(&b).await.pair_state, PairState::RequestedByPeer);
        b.reject_pair(TABLET_ID).await.unwrap();
        assert_eq!(finished(&rx).await, (false, "user".to_owned()));
        let d = tablet(&b).await;
        assert_eq!(d.pair_state, PairState::None);
        assert_eq!(d.pairing_sas, "");
        assert_eq!(pair_view(d.pair_state, &d.pairing_sas), PairView::Idle);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn our_request_waits_for_the_peer_then_confirms() {
        let (b, rx) = backend();
        b.request_pair_scripted(TABLET_ID, Duration::from_millis(200), None)
            .await
            .unwrap();
        let d = tablet(&b).await;
        assert_eq!(
            pair_view(d.pair_state, &d.pairing_sas),
            PairView::WaitingForPeer
        );
        tokio::time::sleep(Duration::from_millis(600)).await;
        let d = tablet(&b).await;
        assert_eq!(
            pair_view(d.pair_state, &d.pairing_sas),
            PairView::Compare {
                sas: OUR_SAS.into(),
                requested_by_peer: false
            }
        );
        b.confirm_pair(TABLET_ID).await.unwrap();
        assert_eq!(finished(&rx).await, (true, String::new()));
        assert!(tablet(&b).await.paired);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn new_failure_reasons_reach_the_ui_with_their_text() {
        for (reason, needle) in [
            ("upgrade", "Update Tetheron on the phone"),
            ("rate", "start pairing from this PC"),
        ] {
            let (b, rx) = backend();
            b.request_pair_scripted(
                TABLET_ID,
                Duration::from_millis(100),
                Some(reason.to_owned()),
            )
            .await
            .unwrap();
            let (success, got) = finished(&rx).await;
            assert!(!success);
            assert_eq!(got, reason);
            let d = tablet(&b).await;
            assert_eq!(d.pair_state, PairState::None);
            assert!(!d.paired);
            let failure = pairing_failure(&d.name, &got);
            assert!(failure.text.contains(needle), "{}", failure.text);
            assert!(failure.text.contains(&d.name));
            assert!(failure.offer_qr);
        }
    }
}
