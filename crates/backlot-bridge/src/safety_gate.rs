//! Fail-closed single-player safety gate.
//!
//! The gate has three states. It starts at [`GateState::Unknown`], moves to
//! [`GateState::Confirmed`] only after the backend has *proved* a single-player session for
//! several consecutive probes, and latches at [`GateState::Tripped`] the moment an Online
//! session or anti-cheat module is seen. "Cannot tell" never counts as safe: an unanswered
//! probe keeps (or returns) the gate to `Unknown`, where hooks pass through and the runtime
//! issues no native calls.

use core::sync::atomic::{AtomicU64, Ordering};

/// One backend answer to "what kind of session is this?".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionProbe {
    /// The backend could not tell (a native did not answer, wrong thread, not attached).
    Unknown,
    /// Every session native answered, and all of them said "not online".
    SinglePlayer,
    /// At least one session native reported an Online / multiplayer session.
    Online,
}

impl SessionProbe {
    /// Folds per-native answers into one probe. `Some(true)` means the native reported an
    /// Online session, `Some(false)` that it reported none, and `None` that it did not answer.
    ///
    /// Any `Some(true)` wins. Otherwise a single `None` (or an empty slice) is `Unknown`.
    pub fn from_answers(answers: &[Option<bool>]) -> Self {
        if answers.contains(&Some(true)) {
            return Self::Online;
        }
        if answers.is_empty() || answers.iter().any(Option::is_none) {
            return Self::Unknown;
        }
        Self::SinglePlayer
    }
}

/// State of a [`SafetyGate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum GateState {
    /// Single-player has not been proved (yet, or any more). Nothing may touch the game.
    Unknown = 0,
    /// Single-player proved for the required number of consecutive probes.
    Confirmed = 1,
    /// Online or anti-cheat was seen. Permanent for the life of the process.
    Tripped = 2,
}

/// One atomic snapshot holds the clean streak in the low word and age in
/// the high word. A heartbeat racing a clean answer must retry from that
/// answer (or vice versa). A stale streak cannot be resurrected.
#[derive(Debug)]
pub struct SafetyGate {
    proof: AtomicU64,
    confirm_after: u32,
}

impl SafetyGate {
    pub const LIVE_CONFIRM_PROBES: u32 = 30;
    /// Tolerate 19 missed monitor beats. The 20th expires proof (about one
    /// second at the 50 ms worker cadence). Only beats count, never wall time.
    pub const MAX_PROBE_AGE: u32 = 19;
    const TRIPPED: u64 = u64::MAX;

    pub const fn new(confirm_after: u32) -> Self {
        Self {
            proof: AtomicU64::new(0),
            confirm_after: if confirm_after == 0 { 1 } else { confirm_after },
        }
    }

    pub fn state(&self) -> GateState {
        let proof = self.proof.load(Ordering::Acquire);
        if proof == Self::TRIPPED {
            GateState::Tripped
        } else if proof as u32 >= self.confirm_after {
            GateState::Confirmed
        } else {
            GateState::Unknown
        }
    }

    /// `true` only while single-player is proved. Hooks and native call sites act on this.
    pub fn is_confirmed(&self) -> bool {
        self.state() == GateState::Confirmed
    }

    pub fn is_tripped(&self) -> bool {
        self.state() == GateState::Tripped
    }

    /// Latches the gate. Never undone.
    pub fn trip(&self) {
        self.proof.store(Self::TRIPPED, Ordering::Release);
    }

    /// Called by the monitor even when the script fiber stops entirely.
    /// Only the heartbeat that revoked a confirmed proof returns true.
    pub fn heartbeat(&self) -> bool {
        let previous = self.proof.try_update(Ordering::AcqRel, Ordering::Acquire, |proof| {
            if proof == Self::TRIPPED || proof == 0 {
                None
            } else if proof >> 32 >= u64::from(Self::MAX_PROBE_AGE) {
                Some(0)
            } else {
                Some(proof + (1 << 32))
            }
        });
        previous.is_ok_and(|proof| {
            proof >> 32 >= u64::from(Self::MAX_PROBE_AGE)
                && proof as u32 >= self.confirm_after
        })
    }

    pub fn observe(&self, probe: SessionProbe, blocked: bool) -> GateState {
        if blocked || probe == SessionProbe::Online {
            self.trip();
            return GateState::Tripped;
        }
        let _ = self.proof.try_update(Ordering::AcqRel, Ordering::Acquire, |proof| {
            if proof == Self::TRIPPED {
                None
            } else if probe == SessionProbe::SinglePlayer {
                Some(u64::from((proof as u32).saturating_add(1)))
            } else {
                Some(0)
            }
        });
        self.state()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stale_confirmation_requires_a_new_clean_streak() {
        let gate = SafetyGate::new(2);
        gate.observe(SessionProbe::SinglePlayer, false);
        gate.observe(SessionProbe::SinglePlayer, false);
        for _ in 0..SafetyGate::MAX_PROBE_AGE {
            assert!(!gate.heartbeat());
            assert!(gate.is_confirmed());
        }
        assert!(gate.heartbeat());
        assert!(!gate.heartbeat());
        assert_eq!(gate.state(), GateState::Unknown);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Unknown);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Confirmed);
        gate.trip();
        gate.heartbeat();
        assert!(gate.is_tripped());
    }

    use super::*;

    #[test]
    fn unanswered_natives_are_never_single_player() {
        assert_eq!(SessionProbe::from_answers(&[]), SessionProbe::Unknown);
        assert_eq!(
            SessionProbe::from_answers(&[None, None, None]),
            SessionProbe::Unknown
        );
        assert_eq!(
            SessionProbe::from_answers(&[Some(false), None, Some(false)]),
            SessionProbe::Unknown
        );
        assert_eq!(
            SessionProbe::from_answers(&[Some(false), Some(false), Some(false)]),
            SessionProbe::SinglePlayer
        );
        assert_eq!(
            SessionProbe::from_answers(&[None, Some(true), None]),
            SessionProbe::Online
        );
    }

    #[test]
    fn gate_confirms_only_after_consecutive_clean_probes() {
        let gate = SafetyGate::new(3);
        assert_eq!(gate.state(), GateState::Unknown);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Unknown);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Unknown);
        // An unanswered probe resets the streak.
        assert_eq!(gate.observe(SessionProbe::Unknown, false), GateState::Unknown);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Unknown);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Unknown);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Confirmed);
        assert!(gate.is_confirmed());
    }

    #[test]
    fn unknown_after_confirm_demotes_and_needs_fresh_proof() {
        let gate = SafetyGate::new(2);
        gate.observe(SessionProbe::SinglePlayer, false);
        gate.observe(SessionProbe::SinglePlayer, false);
        assert!(gate.is_confirmed());
        assert_eq!(gate.observe(SessionProbe::Unknown, false), GateState::Unknown);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Unknown);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Confirmed);
    }

    #[test]
    fn online_or_veto_latches_from_any_state() {
        let gate = SafetyGate::new(1);
        assert_eq!(gate.observe(SessionProbe::Online, false), GateState::Tripped);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Tripped);

        let gate = SafetyGate::new(1);
        gate.observe(SessionProbe::SinglePlayer, false);
        assert!(gate.is_confirmed());
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, true), GateState::Tripped);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Tripped);
        assert!(!gate.is_confirmed());
    }

    #[test]
    fn zero_confirm_count_still_needs_one_clean_probe() {
        let gate = SafetyGate::new(0);
        assert_eq!(gate.state(), GateState::Unknown);
        assert_eq!(gate.observe(SessionProbe::SinglePlayer, false), GateState::Confirmed);
    }
}
