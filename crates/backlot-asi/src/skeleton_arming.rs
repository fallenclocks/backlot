//! One-shot hand-off of a deferred hook between the script fiber and the bootstrap thread.
//!
//! In ScriptHookRDR2 mode the skeleton hook is prepared on the script fiber (where the
//! native backend lives) but may only be installed once the safety gate confirms, and that
//! wait happens on the bootstrap thread. [`DeferredHookSlot`] is the meeting point:
//!
//! 1. the fiber parks a plan (or says there is none) before the session's first step;
//! 2. the bootstrap thread installs the plan once, and only while the gate is confirmed;
//! 3. the fiber closes the slot when the session ends, taking the hook out again.
//!
//! Every transition happens under one mutex and the install itself runs while that mutex is
//! held. A teardown that races an install therefore waits for it and then removes the hook,
//! so a hook can never be left installed behind a closed slot, and it can never be installed
//! twice. The mutex is only touched at startup, at arming and at teardown, never per tick.
//!
//! The slot is deliberately one-shot: once closed it stays closed, matching the one session
//! a process ever runs.

use std::sync::{Mutex, MutexGuard, PoisonError};

use backlot_bridge::GateState;
use backlot_native::LiveBackendMode;

/// A hook that is installed in the game and has to be taken out again.
pub(crate) trait Uninstall {
    fn uninstall(&mut self);
}

/// `true` when a bound session should look for the skeleton symbols at all.
///
/// Only a session that really runs on ScriptHookRDR2's script fiber, with a backend that
/// connected to ScriptHookRDR2, qualifies. The stub fallback session stays inert.
pub(crate) fn should_prepare_skeleton_hook(
    on_scripthook_fiber: bool,
    mode: LiveBackendMode,
) -> bool {
    on_scripthook_fiber && mode == LiveBackendMode::ScriptHookRdr2
}

#[derive(Debug)]
enum SlotState<P, D> {
    /// The fiber has not said yet whether there is anything to arm.
    Pending,
    /// A plan is parked and waits for the gate.
    Planned(P),
    /// The fiber found nothing to arm.
    NoPlan,
    /// The install is running. Another thread can only observe this state after the install
    /// panicked, because the mutex is held for the whole install.
    Arming,
    /// The hook is installed and owned by the slot.
    Armed(D),
    /// The session is gone, or arming ended without a hook. Terminal.
    Closed,
}

/// Result of one [`DeferredHookSlot::arm_if_confirmed`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArmOutcome {
    /// Nothing decided yet: no plan has been parked so far, or the gate is not confirmed at
    /// this moment. Ask again later.
    NotReady,
    /// Decided without installing: the fiber parked no plan, the slot was already armed, or
    /// the session is gone.
    NothingToArm,
    /// The gate tripped before the install started. The plan was dropped.
    AbandonedOnTrip,
    /// The hook is installed and the slot owns it.
    Armed,
    /// The install was attempted and failed. Nothing is installed.
    InstallFailed,
    /// The hook was installed, but the gate tripped meanwhile, so it was removed again.
    RevokedOnTrip,
}

/// Result of [`DeferredHookSlot::close`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseOutcome {
    /// An installed hook was removed.
    Uninstalled,
    /// A plan that was never armed was dropped.
    PlanDropped,
    /// There was nothing to remove.
    NothingInstalled,
}

/// Meeting point for a plan `P` that installs into a hook `D`. See the module docs.
#[derive(Debug)]
pub(crate) struct DeferredHookSlot<P, D> {
    state: Mutex<SlotState<P, D>>,
}

impl<P, D: Uninstall> DeferredHookSlot<P, D> {
    pub(crate) const fn new() -> Self {
        Self {
            state: Mutex::new(SlotState::Pending),
        }
    }

    /// A panic inside an install poisons the mutex. The state it leaves behind (`Arming`) is
    /// still meaningful, so later callers carry on with it instead of giving up.
    fn lock(&self) -> MutexGuard<'_, SlotState<P, D>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fiber side, before the session's first step: parks the plan, or records that there is
    /// nothing to arm. Returns `false` (dropping the plan) when the slot was already used.
    pub(crate) fn park(&self, plan: Option<P>) -> bool {
        let mut state = self.lock();
        if !matches!(*state, SlotState::Pending) {
            return false;
        }
        *state = match plan {
            Some(plan) => SlotState::Planned(plan),
            None => SlotState::NoPlan,
        };
        true
    }

    /// Bootstrap side: installs the parked plan, but only while `gate_state` reports
    /// `Confirmed`, and at most once for the life of the slot.
    ///
    /// The gate is read again after the install. If it tripped in between, the fresh hook is
    /// removed on the spot rather than left for the session teardown.
    pub(crate) fn arm_if_confirmed(
        &self,
        gate_state: impl Fn() -> GateState,
        install: impl FnOnce(P) -> Option<D>,
    ) -> ArmOutcome {
        let mut state = self.lock();
        match *state {
            SlotState::Pending => return ArmOutcome::NotReady,
            SlotState::Planned(_) => {}
            _ => return ArmOutcome::NothingToArm,
        }
        match gate_state() {
            GateState::Confirmed => {}
            GateState::Unknown => return ArmOutcome::NotReady,
            GateState::Tripped => {
                *state = SlotState::Closed;
                return ArmOutcome::AbandonedOnTrip;
            }
        }
        let plan = match std::mem::replace(&mut *state, SlotState::Arming) {
            SlotState::Planned(plan) => plan,
            other => {
                *state = other;
                return ArmOutcome::NothingToArm;
            }
        };
        let Some(mut hook) = install(plan) else {
            *state = SlotState::Closed;
            return ArmOutcome::InstallFailed;
        };
        if gate_state() == GateState::Tripped {
            hook.uninstall();
            *state = SlotState::Closed;
            return ArmOutcome::RevokedOnTrip;
        }
        *state = SlotState::Armed(hook);
        ArmOutcome::Armed
    }

    /// Session teardown: removes the hook if one is installed and closes the slot for good.
    /// Blocks while an install is in flight, then removes that hook too.
    pub(crate) fn close(&self) -> CloseOutcome {
        let mut state = self.lock();
        match std::mem::replace(&mut *state, SlotState::Closed) {
            SlotState::Armed(mut hook) => {
                hook.uninstall();
                CloseOutcome::Uninstalled
            }
            SlotState::Planned(_) => CloseOutcome::PlanDropped,
            SlotState::Pending | SlotState::NoPlan | SlotState::Arming | SlotState::Closed => {
                CloseOutcome::NothingInstalled
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        sync::{
            atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering},
            mpsc, Arc,
        },
        time::Duration,
    };

    /// Counts what a real detour would do to the game.
    #[derive(Debug, Default)]
    struct Counters {
        installs: AtomicU32,
        uninstalls: AtomicU32,
        /// Hooks currently installed: +1 on install, -1 on uninstall.
        live: AtomicI32,
    }

    #[derive(Debug)]
    struct FakePlan(Arc<Counters>);

    #[derive(Debug)]
    struct FakeHook(Arc<Counters>);

    impl FakePlan {
        fn install(self) -> Option<FakeHook> {
            self.0.installs.fetch_add(1, Ordering::SeqCst);
            self.0.live.fetch_add(1, Ordering::SeqCst);
            Some(FakeHook(self.0))
        }
    }

    impl Uninstall for FakeHook {
        fn uninstall(&mut self) {
            self.0.uninstalls.fetch_add(1, Ordering::SeqCst);
            self.0.live.fetch_sub(1, Ordering::SeqCst);
        }
    }

    type Slot = DeferredHookSlot<FakePlan, FakeHook>;

    fn parked_slot() -> (Slot, Arc<Counters>) {
        let counters = Arc::new(Counters::default());
        let slot = Slot::new();
        assert!(slot.park(Some(FakePlan(Arc::clone(&counters)))));
        (slot, counters)
    }

    fn confirmed() -> GateState {
        GateState::Confirmed
    }

    fn counts(c: &Counters) -> (u32, u32, i32) {
        (
            c.installs.load(Ordering::SeqCst),
            c.uninstalls.load(Ordering::SeqCst),
            c.live.load(Ordering::SeqCst),
        )
    }

    #[test]
    fn only_a_scripthook_fiber_session_with_a_scripthook_backend_prepares_the_hook() {
        assert!(should_prepare_skeleton_hook(true, LiveBackendMode::ScriptHookRdr2));
        // The stub fallback session must stay inert, whatever the backend claims.
        assert!(!should_prepare_skeleton_hook(false, LiveBackendMode::StubFallback));
        assert!(!should_prepare_skeleton_hook(false, LiveBackendMode::ScriptHookRdr2));
        assert!(!should_prepare_skeleton_hook(false, LiveBackendMode::DirectRage));
        // A fiber session whose backend did not connect has nothing to hook either.
        assert!(!should_prepare_skeleton_hook(true, LiveBackendMode::StubFallback));
        assert!(!should_prepare_skeleton_hook(true, LiveBackendMode::DirectRage));
    }

    #[test]
    fn a_parked_plan_installs_once_and_teardown_removes_it_once() {
        let (slot, c) = parked_slot();
        assert_eq!(slot.arm_if_confirmed(confirmed, FakePlan::install), ArmOutcome::Armed);
        assert_eq!(counts(&c), (1, 0, 1));

        // A second arming pass finds nothing left to do.
        assert_eq!(
            slot.arm_if_confirmed(confirmed, FakePlan::install),
            ArmOutcome::NothingToArm
        );
        assert_eq!(counts(&c), (1, 0, 1));

        assert_eq!(slot.close(), CloseOutcome::Uninstalled);
        assert_eq!(slot.close(), CloseOutcome::NothingInstalled);
        assert_eq!(counts(&c), (1, 1, 0));
    }

    #[test]
    fn nothing_is_installed_while_the_gate_is_not_confirmed() {
        let (slot, c) = parked_slot();
        assert_eq!(
            slot.arm_if_confirmed(|| GateState::Unknown, FakePlan::install),
            ArmOutcome::NotReady
        );
        assert_eq!(counts(&c), (0, 0, 0));

        // The plan survived the refused attempt and arms once the gate confirms.
        assert_eq!(slot.arm_if_confirmed(confirmed, FakePlan::install), ArmOutcome::Armed);
        assert_eq!(counts(&c), (1, 0, 1));
    }

    #[test]
    fn arming_waits_for_a_plan_that_is_parked_late() {
        let c = Arc::new(Counters::default());
        let slot = Slot::new();
        assert_eq!(
            slot.arm_if_confirmed(confirmed, FakePlan::install),
            ArmOutcome::NotReady
        );
        assert!(slot.park(Some(FakePlan(Arc::clone(&c)))));
        assert_eq!(slot.arm_if_confirmed(confirmed, FakePlan::install), ArmOutcome::Armed);
        assert_eq!(counts(&c), (1, 0, 1));
    }

    #[test]
    fn a_session_without_a_plan_settles_arming_without_an_install() {
        let slot = Slot::new();
        assert!(slot.park(None));
        assert_eq!(
            slot.arm_if_confirmed(confirmed, FakePlan::install),
            ArmOutcome::NothingToArm
        );
        assert_eq!(slot.close(), CloseOutcome::NothingInstalled);
    }

    #[test]
    fn a_trip_before_the_install_drops_the_plan_for_good() {
        let (slot, c) = parked_slot();
        assert_eq!(
            slot.arm_if_confirmed(|| GateState::Tripped, FakePlan::install),
            ArmOutcome::AbandonedOnTrip
        );
        assert_eq!(
            slot.arm_if_confirmed(confirmed, FakePlan::install),
            ArmOutcome::NothingToArm
        );
        assert_eq!(slot.close(), CloseOutcome::NothingInstalled);
        assert_eq!(counts(&c), (0, 0, 0));
    }

    #[test]
    fn a_trip_during_the_install_removes_the_hook_at_once() {
        let (slot, c) = parked_slot();
        let reads = Cell::new(0u32);
        // Confirmed when arming starts, tripped by the time the install returns.
        let gate = || {
            reads.set(reads.get() + 1);
            if reads.get() == 1 {
                GateState::Confirmed
            } else {
                GateState::Tripped
            }
        };
        assert_eq!(
            slot.arm_if_confirmed(gate, FakePlan::install),
            ArmOutcome::RevokedOnTrip
        );
        assert_eq!(counts(&c), (1, 1, 0));

        // Teardown must not remove it a second time.
        assert_eq!(slot.close(), CloseOutcome::NothingInstalled);
        assert_eq!(counts(&c), (1, 1, 0));
    }

    #[test]
    fn losing_the_proof_without_a_trip_keeps_an_armed_hook_until_teardown() {
        let (slot, c) = parked_slot();
        let reads = Cell::new(0u32);
        let gate = || {
            reads.set(reads.get() + 1);
            if reads.get() == 1 {
                GateState::Confirmed
            } else {
                GateState::Unknown
            }
        };
        assert_eq!(slot.arm_if_confirmed(gate, FakePlan::install), ArmOutcome::Armed);
        assert_eq!(counts(&c), (1, 0, 1));
        assert_eq!(slot.close(), CloseOutcome::Uninstalled);
        assert_eq!(counts(&c), (1, 1, 0));
    }

    #[test]
    fn teardown_before_arming_drops_the_plan_and_blocks_any_later_install() {
        let (slot, c) = parked_slot();
        assert_eq!(slot.close(), CloseOutcome::PlanDropped);
        assert_eq!(
            slot.arm_if_confirmed(confirmed, FakePlan::install),
            ArmOutcome::NothingToArm
        );
        assert_eq!(counts(&c), (0, 0, 0));
    }

    #[test]
    fn a_failed_install_leaves_nothing_behind() {
        let (slot, c) = parked_slot();
        assert_eq!(
            slot.arm_if_confirmed(confirmed, |_plan| None),
            ArmOutcome::InstallFailed
        );
        assert_eq!(
            slot.arm_if_confirmed(confirmed, FakePlan::install),
            ArmOutcome::NothingToArm
        );
        assert_eq!(slot.close(), CloseOutcome::NothingInstalled);
        assert_eq!(counts(&c), (0, 0, 0));
    }

    #[test]
    fn a_used_or_closed_slot_rejects_further_plans() {
        let (slot, c) = parked_slot();
        assert!(!slot.park(Some(FakePlan(Arc::clone(&c)))));
        assert!(!slot.park(None));
        assert_eq!(slot.arm_if_confirmed(confirmed, FakePlan::install), ArmOutcome::Armed);
        assert_eq!(slot.close(), CloseOutcome::Uninstalled);

        // Closed is terminal: a plan parked afterwards is dropped, never installed.
        assert!(!slot.park(Some(FakePlan(Arc::clone(&c)))));
        assert_eq!(
            slot.arm_if_confirmed(confirmed, FakePlan::install),
            ArmOutcome::NothingToArm
        );
        assert_eq!(counts(&c), (1, 1, 0));
    }

    #[test]
    fn teardown_racing_an_install_waits_and_then_removes_the_hook() {
        let (slot, c) = parked_slot();
        let slot = Arc::new(slot);
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let close_returned = Arc::new(AtomicBool::new(false));

        let armer = {
            let slot = Arc::clone(&slot);
            std::thread::spawn(move || {
                slot.arm_if_confirmed(confirmed, |plan| {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    plan.install()
                })
            })
        };
        started_rx.recv().unwrap();

        let closer = {
            let slot = Arc::clone(&slot);
            let close_returned = Arc::clone(&close_returned);
            std::thread::spawn(move || {
                let outcome = slot.close();
                close_returned.store(true, Ordering::SeqCst);
                outcome
            })
        };

        // The install is still in flight, so the teardown cannot have finished.
        std::thread::sleep(Duration::from_millis(50));
        assert!(!close_returned.load(Ordering::SeqCst));
        assert_eq!(counts(&c), (0, 0, 0));

        release_tx.send(()).unwrap();
        assert_eq!(armer.join().unwrap(), ArmOutcome::Armed);
        assert_eq!(closer.join().unwrap(), CloseOutcome::Uninstalled);
        assert_eq!(counts(&c), (1, 1, 0));
    }

    #[test]
    fn a_panicking_install_does_not_wedge_the_teardown() {
        let (slot, c) = parked_slot();
        let slot = Arc::new(slot);
        let panicked = {
            let slot = Arc::clone(&slot);
            std::thread::spawn(move || {
                slot.arm_if_confirmed(confirmed, |_plan| -> Option<FakeHook> {
                    panic!("install blew up")
                })
            })
            .join()
        };
        assert!(panicked.is_err());

        assert_eq!(slot.close(), CloseOutcome::NothingInstalled);
        assert_eq!(
            slot.arm_if_confirmed(confirmed, FakePlan::install),
            ArmOutcome::NothingToArm
        );
        assert_eq!(counts(&c), (0, 0, 0));
    }
}
