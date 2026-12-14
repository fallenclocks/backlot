//! Temporary fitting clothes belong to an actor, independent of the selected preset.
use super::*;
use backlot_bridge::bridge::ExactOutfit;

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

    pub(super) fn cancel(&mut self) {
        if self.pending.take().is_some() {
            self.status = "Cancelled";
        }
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
        self.apply_fit(slot)?;
        if requested && self.bodies.clothing[slot].saved.is_none() {
            let target = self.bodies.fits[slot].expect("successful fit").target;
            if self.fitting_busy(target.handle) || target.binding.is_none() {
                self.bodies.clothing[slot].status = "Actor busy or unknown";
                self.push_toast_warning("Fitting clothes", "Actor busy or unknown");
            } else {
                self.bodies.clothing[slot].pending = Some(Pending {
                    sent: self.last_tick,
                    title: "Fitting clothes".into(),
                    message: String::with_capacity(48),
                });
            }
        }
        Ok(())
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
        } else if self.fitting_busy(actor)
            || !self.live_capabilities().contains(Capability::GameCommands)
            || !self.pair_member_current(fit.target, slot)
            || self.same_body_owner(fit.target) != Some(true)
        {
            "Actor busy or unknown"
        } else if fit.state == FitState::Queued {
            return;
        } else if fit.state != FitState::Active || self.fit_actor(slot).is_none() {
            "Fit unconfirmed"
        } else {
            self.remove_for_fitting(slot, fit.target)
        };
        self.bodies.clothing[slot].status = reason;
        if let Some(mut warning) = self.bodies.clothing[slot]
            .pending
            .take()
            .filter(|_| !reason.is_empty())
        {
            warning.message.push_str(reason);
            self.push_toast_warning(warning.title, warning.message);
        }
    }

    fn remove_for_fitting(&mut self, slot: usize, target: Target) -> &'static str {
        let actor = target.handle;
        let Some((owner, original)) = self.bridge.capture_exact_outfit(actor) else {
            return "No exact restore";
        };
        if owner == 0
            || original.model == 0
            || original.count == 0
            || !original
                .components
                .get(..original.count)
                .is_some_and(|layers| {
                    layers.iter().all(|e| {
                        e.component_hash != 0 && e.category_hash != 0 && e.wearable_state_hash != 0
                    })
                })
        {
            return "Incomplete outfit";
        }
        let Some(removed) = self.bridge.fitting_clothing_count(actor, owner) else {
            return "No exact restore";
        };
        if removed == 0 || removed >= original.count {
            return "No supported clothing";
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
        self.bodies.clothing[slot].cancel();
        let Some(mut saved) = self.bodies.clothing[slot].saved.take() else {
            return Ok(());
        };
        if saved.last_attempt == Some(self.last_tick) {
            self.bodies.clothing[slot].saved = Some(saved);
            return Err("Waiting for exact outfit restore");
        }
        match self.same_body_owner(saved.target) {
            Some(false) => {
                self.bodies.clothing[slot].status = "Actor replaced";
                return Ok(());
            }
            Some(true)
                if self.bridge.restore_exact_outfit(
                    saved.target.handle,
                    saved.owner.0,
                    &saved.original,
                ) =>
            {
                self.bodies.clothing[slot].status = "Restored";
                return Ok(());
            }
            _ => {}
        }
        saved.retry = true;
        saved.last_attempt = Some(self.last_tick);
        saved.failures = saved.failures.saturating_add(1);
        self.bodies.clothing[slot].saved = Some(saved);
        Err("Waiting for exact outfit restore")
    }

    pub(crate) fn dress_before_scene(&mut self) -> Result<(), &'static str> {
        self.bodies.remove_on_apply = false;
        if self.coat_restore_pending() {
            return Err("Retry outfit restoration before playing");
        }
        let player = self.dress_fit(0);
        let npc = self.dress_fit(1);
        player.and(npc)
    }
}
