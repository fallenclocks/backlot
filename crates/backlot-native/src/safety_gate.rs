//! Process-wide safety gate read by every hook entry.
//!
//! The runtime session drives this gate from the script fiber. Hook entries only read it:
//! while it is anything but confirmed they call the game's original function and do nothing
//! else, so a trip takes effect on the very next call without waiting for an uninstall.

use backlot_bridge::SafetyGate;

static GLOBAL_SAFETY_GATE: SafetyGate = SafetyGate::new(SafetyGate::LIVE_CONFIRM_PROBES);

/// The one gate shared by the live session, the native backend and every hook entry.
pub fn global_safety_gate() -> &'static SafetyGate {
    &GLOBAL_SAFETY_GATE
}

/// `true` only while the process gate has proved single-player.
#[inline]
pub fn hooks_permitted() -> bool {
    GLOBAL_SAFETY_GATE.is_confirmed()
}

/// Runs a hook body under the two rules every hook entry must follow: do nothing unless the
/// gate is confirmed, and never let a panic unwind into the game.
///
/// Returns `None` when the body was skipped or panicked; the caller then just calls the
/// original function. A panic also latches the gate, because Backlot's state can no longer
/// be trusted.
#[inline]
pub fn hook_entry_guard<R>(body: impl FnOnce() -> R) -> Option<R> {
    if !hooks_permitted() {
        return None;
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
        Ok(value) => Some(value),
        Err(_) => {
            GLOBAL_SAFETY_GATE.trip();
            None
        }
    }
}
