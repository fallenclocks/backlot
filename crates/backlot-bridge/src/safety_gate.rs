//! Fail-closed single-player safety gate.
//!
//! The gate has three states. It starts at [`GateState::Unknown`], moves to
//! [`GateState::Confirmed`] only after the backend has *proved* a single-player session for
//! several consecutive probes, and latches at [`GateState::Tripped`] the moment an Online
//! session or anti-cheat module is seen. "Cannot tell" never counts as safe: an unanswered
//! probe keeps (or returns) the gate to `Unknown`, where hooks pass through and the runtime
//! issues no native calls.

use core::sync::atomic::{AtomicU32, AtomicU8, Ordering};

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

impl GateState {
    const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Confirmed,
            2 => Self::Tripped,
            _ => Self::Unknown,
        }
    }
}

/// Lock-free, allocation-free gate that every hook entry and native call site can read.
#[derive(Debug)]
pub struct SafetyGate {
    state: AtomicU8,
    clean_streak: AtomicU32,
    confirm_after: u32,
}

impl SafetyGate {
    /// Consecutive clean probes a live game process must see before the gate confirms.
    pub const LIVE_CONFIRM_PROBES: u32 = 30;

    /// Creates a gate that confirms after `confirm_after` consecutive clean probes (minimum 1).
    pub const fn new(confirm_after: u32) -> Self {
        Self {
            state: AtomicU8::new(GateState::Unknown as u8),
            clean_streak: AtomicU32::new(0),
            confirm_after: if confirm_after == 0 { 1 } else { confirm_after },
        }
    }

    pub fn state(&self) -> GateState {
        GateState::from_u8(self.state.load(Ordering::Acquire))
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
        self.clean_streak.store(0, Ordering::Release);
        self.state.store(GateState::Tripped as u8, Ordering::Release);
    }

    /// Feeds one probe into the gate and returns the resulting state.
    ///
    /// `blocked` carries any out-of-band veto (anti-cheat module loaded, Online launch flag).
    pub fn observe(&self, probe: SessionProbe, blocked: bool) -> GateState {
        if self.is_tripped() {
            return GateState::Tripped;
        }
        if blocked || probe == SessionProbe::Online {
            self.trip();
            return GateState::Tripped;
        }
        match probe {
            SessionProbe::SinglePlayer => {
                let streak = self
                    .clean_streak
                    .load(Ordering::Acquire)
                    .saturating_add(1);
                self.clean_streak.store(streak, Ordering::Release);
                if streak >= self.confirm_after {
                    // Never overwrite a concurrent trip.
                    let _ = self.state.compare_exchange(
                        GateState::Unknown as u8,
                        GateState::Confirmed as u8,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                }
            }
            SessionProbe::Unknown => {
                self.clean_streak.store(0, Ordering::Release);
                // Fail closed without latching: proof has to be re-established.
                let _ = self.state.compare_exchange(
                    GateState::Confirmed as u8,
                    GateState::Unknown as u8,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
            SessionProbe::Online => {}
        }
        self.state()
    }
}

#[cfg(test)]
mod tests {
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
