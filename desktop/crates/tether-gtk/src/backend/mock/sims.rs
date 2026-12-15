// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests of the mock's SIMs: two by default, the `TETHER_MOCK_SIMS` variants,
//! and a call that is refused until a SIM is chosen.

use super::{sim_count_for, MockBackend, PHONE_ID};
use crate::backend::calls::{dial_sim_error, sim_choice_label, sim_for_number, DialSimError};
use crate::backend::{Backend, BackendError};

#[test]
fn sim_count_follows_the_setting() {
    assert_eq!(sim_count_for(None), 2);
    assert_eq!(sim_count_for(Some("2")), 2);
    assert_eq!(sim_count_for(Some("ask")), 2);
    assert_eq!(sim_count_for(Some("1")), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn phone_has_two_named_sims_and_a_log_that_uses_both() {
    std::env::remove_var("TETHER_MOCK_SIMS");
    let (tx, _rx) = async_channel::unbounded();
    let b = MockBackend::new(tx);
    let phone = b
        .list_devices()
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.id == PHONE_ID)
        .unwrap();
    assert_eq!(phone.sims.len(), 2);
    // The daemon sends five fields per SIM: number and carrier.
    assert_eq!(sim_choice_label(&phone.sims, 0), "SIM 1 · Telia");
    assert_eq!(sim_choice_label(&phone.sims, 1), "SIM 2 · Lebara");
    // Every thread says which SIM a reply uses, and the phone has that SIM.
    let threads = b.get_conversations(PHONE_ID, 0, 0).await.unwrap();
    assert!(!threads.is_empty());
    for t in &threads {
        let sim = t.reply_sim.expect("mock threads name a SIM");
        assert!(phone.sims.iter().any(|s| s.sub_id == sim));
    }
    assert!(threads.iter().any(|t| t.reply_sim == Some(2)));

    let log = b.get_call_log(PHONE_ID, 0, 80).await.unwrap();
    for sim in &phone.sims {
        assert!(log.iter().any(|e| e.sub_id == sim.sub_id));
    }
    // The dialer's choice for a number is the SIM of its newest entry.
    let newest = log.iter().max_by_key(|e| e.date_ms).unwrap();
    let same: Vec<_> = log
        .iter()
        .filter(|e| e.number == newest.number)
        .cloned()
        .collect();
    assert_eq!(
        sim_for_number(&same, &newest.number, &phone.sims),
        Some(newest.sub_id)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dial_without_a_sim_is_refused_when_the_phone_has_no_default() {
    let (tx, _rx) = async_channel::unbounded();
    let b = MockBackend::new(tx);
    // With a default for calls, no SIM is fine.
    b.state.lock().await.no_default_call_sim = false;
    b.dial(PHONE_ID, "+45 11 22 33 44", -1).await.unwrap();

    b.state.lock().await.no_default_call_sim = true;
    match b.dial(PHONE_ID, "+45 55 66 77 88", -1).await {
        Err(BackendError::Daemon(text)) => {
            assert_eq!(dial_sim_error(&text), Some(DialSimError::ChooseSim));
        }
        other => panic!("expected choose_sim, got {other:?}"),
    }
    // The call placed with the chosen SIM goes through and carries it.
    b.dial(PHONE_ID, "+45 55 66 77 88", 2).await.unwrap();
    let phone = b
        .list_devices()
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.id == PHONE_ID)
        .unwrap();
    assert!(phone.calls.iter().any(|c| c.sub_id == 2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dial_with_a_sim_the_phone_lacks_is_refused() {
    let (tx, _rx) = async_channel::unbounded();
    let b = MockBackend::new(tx);
    for missing in [0, 7] {
        match b.dial(PHONE_ID, "+45 11 22 33 44", missing).await {
            Err(BackendError::Daemon(text)) => {
                assert_eq!(dial_sim_error(&text), Some(DialSimError::UnknownSim));
            }
            other => panic!("expected unknown_sim, got {other:?}"),
        }
    }
}
