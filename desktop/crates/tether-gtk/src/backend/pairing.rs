// SPDX-License-Identifier: GPL-3.0-or-later
//! Pairing as the UI sees it (ADR-0020): what to show for a `PairState` and
//! `PairingSas`, and the sentence for every `PairingFinished` reason.
//!
//! With the commit/reveal exchange the daemon knows no code until the other
//! device's reveal has arrived. It reports a request from the phone only
//! then, as `requested_by_peer` together with the code. The UI still never
//! trusts that: a pairing state without six digits (an older or a faulty
//! daemon) is shown as a waiting state, never as an empty code.

use super::PairState;
use crate::i18n::gettext_f;

/// What the pairing card and the pairing prompt show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairView {
    /// No pairing in progress.
    Idle,
    /// We asked; the other device has not answered yet.
    WaitingForPeer,
    /// A pairing is running, and the code is not known yet.
    WaitingForCode,
    /// Both devices show a code; the user compares them.
    Compare {
        /// Six digits.
        sas: String,
        /// The other device started the pairing.
        requested_by_peer: bool,
    },
}

impl PairView {
    /// The code to compare, if there is one to show.
    pub fn sas(&self) -> Option<&str> {
        match self {
            Self::Compare { sas, .. } => Some(sas),
            _ => None,
        }
    }
}

/// True for the six digits the daemon sends as `PairingSas`.
pub fn is_sas(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

/// Map `PairState` and `PairingSas` to what the user sees. Anything that is
/// not six digits counts as "no code yet".
pub fn pair_view(state: PairState, sas: &str) -> PairView {
    match state {
        PairState::None | PairState::Paired => PairView::Idle,
        PairState::RequestedByUs => PairView::WaitingForPeer,
        PairState::RequestedByPeer | PairState::Confirming => {
            if is_sas(sas) {
                PairView::Compare {
                    sas: sas.to_owned(),
                    requested_by_peer: state == PairState::RequestedByPeer,
                }
            } else {
                PairView::WaitingForCode
            }
        }
    }
}

/// How a failed pairing is told to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingFailure {
    /// One or two complete sentences.
    pub text: String,
    /// Pairing with the QR code gets around the cause: offer it.
    pub offer_qr: bool,
    /// Short enough, and expected enough, for a toast. Everything else is
    /// shown in a dialog so that the advice can be read.
    pub brief: bool,
}

/// The sentence for `PairingFinished(success = false, reason)`. `name` is the
/// other device's name. Reasons: `docs/reference/protocol.md`, "Pairing".
pub fn pairing_failure(name: &str, reason: &str) -> PairingFailure {
    // Translators: in all these sentences {name} is the name of the other
    // device (the phone).
    let (text, offer_qr, brief) = match reason {
        "user" => (
            gettext_f("Pairing with {name} was declined.", &[("name", &name)]),
            false,
            true,
        ),
        "timeout" => (
            gettext_f(
                "Pairing with {name} timed out. The code was not confirmed on both devices within one minute.",
                &[("name", &name)],
            ),
            false,
            false,
        ),
        "mismatch" => (
            gettext_f(
                "Pairing with {name} was stopped because the two devices did not agree on the pairing data. Try again. If this happens again, do not pair on this network.",
                &[("name", &name)],
            ),
            false,
            false,
        ),
        "busy" => (
            gettext_f(
                "{name} is busy with another pairing request. Finish or close that request, then try again.",
                &[("name", &name)],
            ),
            false,
            false,
        ),
        "disconnected" => (
            gettext_f(
                "The connection to {name} was lost before pairing finished. Check that both devices are on the same network, then try again.",
                &[("name", &name)],
            ),
            false,
            false,
        ),
        "upgrade" => (
            gettext_f(
                "{name} runs a version of Tetheron from before a security fix for pairing with a code. Update Tetheron on the phone, or pair with the QR code, which works across versions.",
                &[("name", &name)],
            ),
            true,
            false,
        ),
        "rate" => (
            gettext_f(
                "There were too many pairing attempts with {name}. Wait a moment, or start pairing from this PC.",
                &[("name", &name)],
            ),
            true,
            false,
        ),
        "" => (
            gettext_f("Pairing with {name} failed.", &[("name", &name)]),
            false,
            true,
        ),
        other => (
            // Translators: {name} is the name of the other device, {reason}
            // a short technical reason code.
            gettext_f(
                "Pairing with {name} failed ({reason}).",
                &[("name", &name), ("reason", &other)],
            ),
            false,
            false,
        ),
    };
    PairingFailure {
        text,
        offer_qr,
        brief,
    }
}

/// The toast for a finished pairing that worked.
pub fn pairing_success(name: &str) -> String {
    // Translators: {name} is the name of the other device; shown as a toast.
    gettext_f("Paired with {name}.", &[("name", &name)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_request_without_code_is_a_waiting_state() {
        assert_eq!(
            pair_view(PairState::RequestedByPeer, ""),
            PairView::WaitingForCode
        );
        assert_eq!(
            pair_view(PairState::Confirming, ""),
            PairView::WaitingForCode
        );
        assert_eq!(pair_view(PairState::RequestedByPeer, "").sas(), None);
    }

    #[test]
    fn placeholders_are_never_shown_as_a_code() {
        for bad in [
            "------",
            "12345",
            "1234567",
            "12 456",
            "abcdef",
            " ",
            "１２３４５６",
        ] {
            assert_eq!(
                pair_view(PairState::RequestedByPeer, bad),
                PairView::WaitingForCode,
                "{bad:?}"
            );
            assert!(!is_sas(bad));
        }
    }

    #[test]
    fn code_is_shown_once_known() {
        assert_eq!(
            pair_view(PairState::RequestedByPeer, "754516"),
            PairView::Compare {
                sas: "754516".into(),
                requested_by_peer: true
            }
        );
        assert_eq!(
            pair_view(PairState::Confirming, "000042"),
            PairView::Compare {
                sas: "000042".into(),
                requested_by_peer: false
            }
        );
        assert_eq!(
            pair_view(PairState::Confirming, "000042").sas(),
            Some("000042")
        );
    }

    #[test]
    fn our_request_waits_for_the_peer_whatever_the_code() {
        assert_eq!(
            pair_view(PairState::RequestedByUs, ""),
            PairView::WaitingForPeer
        );
        assert_eq!(
            pair_view(PairState::RequestedByUs, "123456"),
            PairView::WaitingForPeer
        );
        assert_eq!(pair_view(PairState::None, "123456"), PairView::Idle);
        assert_eq!(pair_view(PairState::Paired, "123456"), PairView::Idle);
    }

    #[test]
    fn every_known_reason_has_its_own_sentence() {
        let reasons = [
            "user",
            "timeout",
            "mismatch",
            "busy",
            "disconnected",
            "upgrade",
            "rate",
        ];
        let mut seen = std::collections::HashSet::new();
        for r in reasons {
            let f = pairing_failure("Pixel 9", r);
            assert!(f.text.contains("Pixel 9"), "{r}: {}", f.text);
            assert!(f.text.ends_with('.'), "{r}: {}", f.text);
            assert!(!f.text.contains('!'), "{r}");
            // The raw reason word is not what the user reads.
            assert!(!f.text.contains(&format!("({r})")), "{r}");
            assert!(seen.insert(f.text.clone()), "{r} repeats another text");
        }
    }

    #[test]
    fn upgrade_says_update_or_use_the_qr_code() {
        let f = pairing_failure("Pixel 9", "upgrade");
        assert!(f.text.contains("Update Tetheron on the phone"));
        assert!(f.text.contains("QR code"));
        assert!(f.offer_qr);
        assert!(!f.brief);
    }

    #[test]
    fn rate_says_wait_or_start_from_this_pc() {
        let f = pairing_failure("Pixel 9", "rate");
        assert!(f.text.contains("Wait a moment"));
        assert!(f.text.contains("start pairing from this PC"));
        assert!(f.offer_qr);
        assert!(!f.brief);
    }

    #[test]
    fn unknown_reason_is_generic_and_keeps_the_raw_reason() {
        let f = pairing_failure("Pixel 9", "frobnicated");
        assert_eq!(f.text, "Pairing with Pixel 9 failed (frobnicated).");
        assert!(!f.offer_qr);
        let f = pairing_failure("Pixel 9", "");
        assert_eq!(f.text, "Pairing with Pixel 9 failed.");
        assert!(f.brief);
    }

    /// GitHub issue 3: the launcher action only set the application id, so
    /// the window opened without the dialog.
    #[test]
    fn launcher_action_asks_for_the_qr_dialog() {
        let desktop = include_str!("../../data/org.tether.Tether.desktop");
        let action = desktop
            .split("[Desktop Action pairing-qr]")
            .nth(1)
            .expect("the pairing-qr action exists");
        let exec = action
            .lines()
            .find_map(|l| l.strip_prefix("Exec="))
            .expect("the action has an Exec line");
        assert_eq!(exec, "tether --pairing-qr");
    }

    #[test]
    fn declining_is_brief() {
        let f = pairing_failure("Pixel 9", "user");
        assert!(f.brief);
        assert!(!f.offer_qr);
    }
}
