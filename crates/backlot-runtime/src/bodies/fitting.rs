//! Temporary fitting clothes belong to an actor, independent of the selected preset.
use super::*;
use backlot_bridge::bridge::ExactOutfit;

const ACTORS: [&str; 2] = ["Player", "NPC"];

#[derive(Debug, Default)]
pub(super) struct Clothing {
    pending: Option<Pending>,
    saved: Option<Saved>,
    status: &'static str,
}

// Reserve the warning on the explicit menu action, outside tick reconciliation.
#[derive(Debug)]
struct Pending {
    sent: TickId,
    title: String,
    message: String,
}

#[derive(Debug)]
struct Saved {
    target: Target,
    owner: Binding,
    original: ExactOutfit,
    removed: usize,
    retry: bool,
    last_attempt: Option<TickId>,
    failures: u8,
}

impl Clothing {
    pub(super) fn fitting_in_progress(&self) -> bool {
        self.pending.is_some() || self.has_snapshot()
    }

    pub(super) fn restoring(&self) -> bool {
        self.saved.as_ref().is_some_and(|saved| saved.retry)
    }

    pub(super) fn has_snapshot(&self) -> bool {
        self.saved.is_some()
    }

    // Save and unload may never receive another tick. Only a bounded teardown
    // drain may bypass the normal once-per-tick limit. All owner checks still run.
    pub(super) fn allow_teardown_attempt(&mut self) {
        if let Some(saved) = &mut self.saved {
            saved.last_attempt = None;
        }
    }

    pub(super) fn retry_paused(&self, tick: TickId) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|s| s.retry && (s.failures >= 3 || s.last_attempt == Some(tick)))
    }

    pub(super) fn label(&self) -> String {
        match &self.saved {
            Some(saved) if saved.retry => "Retry restore".into(),
            Some(saved) => format!("{} removed", saved.removed),
            None if self.pending.is_some() => "Waiting for fit".into(),
            None if self.status.is_empty() => "No changes".into(),
            None => self.status.into(),
        }
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    // The existing save worker drains on shutdown. Retry transient contention
    // next tick without allocating, blocking, or touching the log file here.
    pub(super) fn flush_body_logs(&mut self) {
        if self.bodies.body_logs.is_empty() {
            return;
        }
        let Some(logger) = &self.logger else { return };
        let Ok(mut ctrl) = self.worker_shared.control.try_lock() else {
            return;
        };
        while ctrl.pending_requests.len() < ctrl.pending_requests.capacity() {
            let Some(event) = self.bodies.body_logs.pop_front() else {
                break;
            };
            ctrl.pending_requests
                .push_back(WorkerRequest::SaveFit(Save::Event(logger.clone(), event)));
        }
        self.worker_shared.wake.notify_all();
    }

    pub(super) fn log_clothing(&mut self, actor: &'static str, result: &'static str) {
        self.log_body_event(Event::new(
            "fitting_clothes",
            actor,
            result,
            [EntityHandle::INVALID; 2],
            "",
        ));
    }

    pub(crate) fn log_body_event(&mut self, event: Event) {
        if self.logger.is_none() {
            return;
        }
        let queue = &mut self.bodies.body_logs;
        if queue.len() == queue.capacity() {
            queue.pop_front();
        }
        queue.push_back(event);
        self.flush_body_logs();
    }

    pub(super) fn clothing_result(&mut self, slot: usize, reason: &'static str) {
        self.bodies.clothing[slot].status = reason;
        self.log_clothing(ACTORS[slot], reason);
    }

    pub(super) fn cancel_clothing(&mut self, slot: usize) {
        if self.bodies.clothing[slot].pending.take().is_some() {
            self.clothing_result(slot, "Cancelled");
        }
    }

    fn fitting_busy(&self, actor: EntityHandle) -> bool {
        self.coat_restore_pending()
            || self.runner.active_count() != 0
            || self.preserves_appearance(actor)
            || [
                LeaseScope::FullBodyScene,
                LeaseScope::Appearance,
                LeaseScope::VehicleSeat,
            ]
            .into_iter()
            .any(|scope| self.leases.has_scope(actor, scope))
    }

    pub(super) fn manual_fit(&mut self, slot: usize) -> Result<(), &'static str> {
        let requested = std::mem::take(&mut self.bodies.remove_on_apply);
        if !requested {
            return self.apply_fit(slot);
        }
        self.log_clothing(ACTORS[slot], "Remove on Apply requested");
        if let Err(reason) = self.apply_fit(slot) {
            self.clothing_result(slot, reason);
            return Err(reason);
        }
        self.request_clothing(slot, false)
    }

    pub(super) fn remove_confirmed_clothing(&mut self, slot: usize) -> Result<(), &'static str> {
        self.log_clothing(ACTORS[slot], "Remove requested");
        self.request_clothing(slot, true)
    }

    fn request_clothing(&mut self, slot: usize, immediate: bool) -> Result<(), &'static str> {
        let reason = if self.bodies.native[slot].active() {
            "Restore native mesh first"
        } else if self.bodies.clothing[slot].saved.is_some() {
            "Dress before removing again"
        } else if self.bodies.clothing[slot].pending.is_some() {
            "Waiting for fit"
        } else if let Some(fit) = self.bodies.fits[slot] {
            if self.safe_mode_active
                || self.fitting_busy(fit.target.handle)
                || fit.target.binding.is_none()
            {
                "Actor busy or unknown"
            } else if immediate && fit.state != FitState::Active {
                "Fit unconfirmed"
            } else {
                self.bodies.clothing[slot].pending = Some(Pending {
                    sent: self.last_tick,
                    title: if slot == 0 {
                        "Player clothing"
                    } else {
                        "NPC clothing"
                    }
                    .into(),
                    message: String::with_capacity(96),
                });
                if immediate {
                    self.reconcile_fitting(slot, fit);
                }
                return Ok(());
            }
        } else {
            "Apply a fit first"
        };
        self.clothing_result(slot, reason);
        Err(reason)
    }

    pub(super) fn reconcile_fitting(&mut self, slot: usize, fit: Fit) {
        let actor = fit.target.handle;
        if let Some(saved) = &self.bodies.clothing[slot].saved {
            if saved.retry || self.fitting_busy(actor) {
                let _ = self.dress_fit(slot);
            }
            return;
        }
        let Some(sent) = self.bodies.clothing[slot].pending.as_ref().map(|p| p.sent) else {
            return;
        };
        let reason = if self.last_tick.saturating_sub(sent) >= 120 {
            "Fit timed out"
        } else if self.safe_mode_active
            || self.fitting_busy(actor)
            || !self.live_capabilities().contains(Capability::GameCommands)
            || !self.pair_member_current(fit.target, slot)
            || self.same_body_owner(fit.target) != Some(true)
        {
            "Actor busy or unknown"
        } else if matches!(
            fit.state,
            FitState::Queued | FitState::Waiting | FitState::RecoverySent(_)
        ) {
            return;
        } else if fit.state != FitState::Active || self.fit_actor(slot).is_none() {
            "Fit unconfirmed"
        } else {
            self.remove_for_fitting(slot, fit.target)
        };
        let success = reason.is_empty();
        let result = if success { "Clothing removed" } else { reason };
        self.clothing_result(slot, result);
        if let Some(mut toast) = self.bodies.clothing[slot].pending.take() {
            if result.len() <= toast.message.capacity() {
                toast.message.push_str(result);
                if success {
                    self.push_toast_success(toast.title, toast.message);
                } else {
                    self.push_toast_warning(toast.title, toast.message);
                }
            }
        }
    }

    fn remove_for_fitting(&mut self, slot: usize, target: Target) -> &'static str {
        let actor = target.handle;
        let Some((owner, original)) = self.bridge.capture_exact_outfit(actor) else {
            // Native probe rechecks its own confirmed gate and fiber affinity.
            return self
                .bridge
                .probe_outfit_capture(actor, true)
                .err()
                .unwrap_or("No exact restore");
        };
        if owner == 0
            || original.model == 0
            || original.model != target.model
            || original.count == 0
            || !original
                .components
                .get(..original.count)
                .is_some_and(|layers| layers.iter().all(|e| e.is_captured()))
        {
            return "Incomplete outfit";
        }
        let Some(removed) = self.bridge.fitting_clothing_count(actor, owner) else {
            return "No exact restore";
        };
        if removed == 0 || removed >= original.count {
            return "No supported clothing";
        }
        if self.same_body_owner(target) != Some(true) {
            return "Actor busy or unknown";
        }
        let ok = self.bridge.remove_fitting_clothing(actor, owner, &original);
        if !ok
            && self
                .bridge
                .capture_exact_outfit(actor)
                .is_some_and(|(id, now)| id == owner && now == original)
        {
            return "Removal failed";
        }
        self.bodies.clothing[slot].saved = Some(Saved {
            target,
            owner: Binding(owner),
            original,
            removed,
            retry: !ok,
            last_attempt: (!ok).then_some(self.last_tick),
            failures: 0,
        });
        if ok {
            ""
        } else {
            "Retry restore"
        }
    }

    pub(super) fn dress_fit(&mut self, slot: usize) -> Result<(), &'static str> {
        self.cancel_clothing(slot);
        let Some(mut saved) = self.bodies.clothing[slot].saved.take() else {
            return Ok(());
        };
        if saved.last_attempt == Some(self.last_tick) {
            self.bodies.clothing[slot].saved = Some(saved);
            return Err("Waiting for exact outfit restore");
        }
        match self.same_body_owner(saved.target) {
            Some(false) => {
                self.clothing_result(slot, "Actor replaced");
                return Ok(());
            }
            Some(true)
                if self.bridge.restore_exact_outfit(
                    saved.target.handle,
                    saved.owner.0,
                    &saved.original,
                ) =>
            {
                self.clothing_result(slot, "Restored");
                return Ok(());
            }
            _ => {}
        }
        if !saved.retry {
            self.clothing_result(slot, "Retry restore");
        }
        saved.retry = true;
        saved.last_attempt = Some(self.last_tick);
        saved.failures = saved.failures.saturating_add(1);
        self.bodies.clothing[slot].saved = Some(saved);
        Err("Waiting for exact outfit restore")
    }

    pub(crate) fn dress_before_scene(&mut self) -> Result<(), &'static str> {
        self.bodies.remove_on_apply = false;
        if self.bodies.native.iter().any(|s| s.transitioning()) {
            return Err("Wait for native mesh confirmation");
        }
        if self.coat_restore_pending() {
            return Err("Retry outfit restoration before playing");
        }
        let player = self.dress_fit(0);
        let npc = self.dress_fit(1);
        player.and(npc)
    }
}
