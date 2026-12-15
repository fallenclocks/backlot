//! Capture native outcomes on the owning fiber. Only the supervisor formats and logs them.
use super::{now_unix_ms, save_safe_mode_state_atomic, GameBridge, LiveBootstrapSession};
use backlot_bridge::core_abi::preparation;

/// Result of closing the local skeleton hook, independent of native game-state restoration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkeletonClose {
    Uninstalled,
    PlanDropped,
    NothingInstalled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Restored,
    Failed(&'static str),
    SkippedGateTripped,
    TimedOut,
    NotNeeded,
}

impl Outcome {
    fn release(needed: bool, pending: bool) -> Self {
        if pending {
            Self::Failed("release pending")
        } else if needed {
            Self::Restored
        } else {
            Self::NotNeeded
        }
    }

    fn success(self) -> bool {
        matches!(self, Self::Restored | Self::NotNeeded)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RestoreReport {
    skeleton_hook: SkeletonClose,
    // Scene releases are acknowledged as a batch by the bridge.
    pub(super) scenes: Outcome,
    fading_poses: Outcome,
    direct_clips: Outcome,
    leases: Outcome,
    visibility: Outcome,
    #[cfg(feature = "menu")]
    preview: Outcome,
    #[cfg(feature = "menu")]
    wardrobe: Outcome,
    #[cfg(feature = "menu")]
    fitting: Outcome,
    #[cfg(feature = "menu")]
    native_meshes: Outcome,
    #[cfg(feature = "menu")]
    test_actor: Outcome,
}

impl RestoreReport {
    pub(super) fn all(value: Outcome) -> Self {
        Self {
            skeleton_hook: SkeletonClose::NothingInstalled,
            scenes: value,
            fading_poses: value,
            direct_clips: value,
            leases: value,
            visibility: value,
            #[cfg(feature = "menu")]
            preview: value,
            #[cfg(feature = "menu")]
            wardrobe: value,
            #[cfg(feature = "menu")]
            fitting: value,
            #[cfg(feature = "menu")]
            native_meshes: value,
            #[cfg(feature = "menu")]
            test_actor: value,
        }
    }

    pub(super) fn success(self) -> bool {
        [
            self.scenes,
            self.fading_poses,
            self.direct_clips,
            self.leases,
            self.visibility,
            #[cfg(feature = "menu")]
            self.preview,
            #[cfg(feature = "menu")]
            self.wardrobe,
            #[cfg(feature = "menu")]
            self.fitting,
            #[cfg(feature = "menu")]
            self.native_meshes,
            #[cfg(feature = "menu")]
            self.test_actor,
        ]
        .into_iter()
        .all(Outcome::success)
    }
}

#[derive(Debug)]
pub(super) struct ShutdownReport {
    path: &'static str,
    pub(super) restore: RestoreReport,
    safe_mode_save: Outcome,
}

impl<B: GameBridge> LiveBootstrapSession<B> {
    fn blocked_restore(&self) -> Option<RestoreReport> {
        if self.halted_by_safety_gate || self.gate.get().is_tripped() {
            Some(RestoreReport::all(Outcome::SkippedGateTripped))
        } else if !self.gate.get().is_confirmed() {
            Some(RestoreReport::all(Outcome::NotNeeded))
        } else {
            None
        }
    }

    pub(super) fn restore_on_fiber(&mut self) -> RestoreReport {
        if let Some(report) = self.blocked_restore() {
            return report;
        }
        let h = &mut self.host;
        if !h.bridge.can_restore_game_state() {
            return RestoreReport::all(Outcome::Failed("off script fiber"));
        }
        let violations = h.bridge.fiber_violations();
        let previous = self
            .last_restore
            .unwrap_or_else(|| RestoreReport::all(Outcome::NotNeeded));
        let scenes = h.runner.active_count() > 0 || h.bridge.has_pending_scene_releases();
        let fading = h.runner.active_fading_release_count() > 0;
        let clips = h.direct_clips.active_count() > 0;
        let leases = h.leases.active_count() > 0;
        #[cfg(feature = "menu")]
        let preview = h.preview_instance().is_some() || h.preview_release_pending();
        #[cfg(feature = "menu")]
        let wardrobe = h.owns_preview_coats();
        #[cfg(feature = "menu")]
        let fitting = h.fitting_pending();
        #[cfg(feature = "menu")]
        let meshes = h.native_mesh_pending();
        #[cfg(feature = "menu")]
        let actor = h.has_test_actor();
        h.prepare_for_save_or_load(self.tick);
        let visibility = h.restore_hidden_vanilla_actors();
        if h.bridge.fiber_violations() != violations {
            return RestoreReport::all(Outcome::Failed("bridge rejected fiber"));
        }
        let mut report = RestoreReport {
            skeleton_hook: SkeletonClose::NothingInstalled,
            scenes: Outcome::release(
                scenes,
                h.runner.active_count() > 0 || h.bridge.has_pending_scene_releases(),
            ),
            fading_poses: Outcome::release(fading, h.runner.active_fading_release_count() > 0),
            direct_clips: Outcome::release(clips, h.direct_clips.active_count() > 0),
            leases: Outcome::release(leases, h.leases.active_count() > 0),
            visibility,
            #[cfg(feature = "menu")]
            preview: Outcome::release(preview, h.preview_release_pending()),
            #[cfg(feature = "menu")]
            wardrobe: Outcome::release(wardrobe, h.coat_restore_pending()),
            #[cfg(feature = "menu")]
            fitting: Outcome::release(fitting, h.fitting_pending()),
            #[cfg(feature = "menu")]
            native_meshes: Outcome::release(meshes, h.native_mesh_pending()),
            #[cfg(feature = "menu")]
            test_actor: Outcome::release(actor, h.has_test_actor()),
        };
        // A deferred scene release may require several fiber passes. Already completed
        // resources, and visibility failures with no remaining handle, survive a retry.
        let keep = |current: &mut Outcome, prior| {
            if *current == Outcome::NotNeeded && prior == Outcome::Restored {
                *current = prior;
            }
        };
        keep(&mut report.scenes, previous.scenes);
        keep(&mut report.fading_poses, previous.fading_poses);
        keep(&mut report.direct_clips, previous.direct_clips);
        keep(&mut report.leases, previous.leases);
        if report.visibility == Outcome::NotNeeded
            && previous.visibility == Outcome::Failed("visibility rejected")
        {
            report.visibility = previous.visibility;
        }
        keep(&mut report.visibility, previous.visibility);
        #[cfg(feature = "menu")]
        {
            keep(&mut report.preview, previous.preview);
            keep(&mut report.wardrobe, previous.wardrobe);
            keep(&mut report.fitting, previous.fitting);
            keep(&mut report.native_meshes, previous.native_meshes);
            keep(&mut report.test_actor, previous.test_actor);
        }
        report
    }

    pub fn shutdown(&mut self) {
        self.finish_shutdown("runtime", true);
    }

    #[doc(hidden)]
    pub fn shutdown_stub(&mut self) {
        self.finish_shutdown("StubFallback", true);
    }

    /// The core supervisor must never retry game work on its own thread.
    #[doc(hidden)]
    pub fn shutdown_after_fiber(&mut self, path: &'static str, hook: SkeletonClose, status: u8) {
        if self.last_restore.is_none() {
            let outcome = match status {
                preparation::NOT_NEEDED => Outcome::NotNeeded,
                preparation::RESTORE_FAILED => Outcome::Failed("fiber preparation failed"),
                preparation::GATE_TRIPPED => Outcome::SkippedGateTripped,
                _ => Outcome::TimedOut,
            };
            self.last_restore = Some(RestoreReport::all(outcome));
        }
        self.finish_shutdown_with_hook(path, false, hook);
    }

    pub(super) fn finish_shutdown(
        &mut self,
        path: &'static str,
        allow_restore: bool,
    ) -> ShutdownReport {
        self.finish_shutdown_with_hook(path, allow_restore, SkeletonClose::NothingInstalled)
    }

    fn finish_shutdown_with_hook(
        &mut self,
        path: &'static str,
        allow_restore: bool,
        hook: SkeletonClose,
    ) -> ShutdownReport {
        let mut restore = if let Some(blocked) = self.blocked_restore() {
            blocked
        } else if let Some(report) = self.last_restore.filter(|r| !allow_restore || r.success()) {
            report
        } else if allow_restore {
            self.restore_on_fiber()
        } else {
            RestoreReport::all(Outcome::TimedOut)
        };
        restore.skeleton_hook = hook;
        self.last_restore = Some(restore);
        // Never let Drop retry visibility on the supervisor or after a gate trip.
        self.host.clear_custom_meshes(self.tick);
        let mut report = ShutdownReport {
            path,
            restore,
            safe_mode_save: Outcome::NotNeeded,
        };
        if !self.halted_by_safety_gate && !self.gate.get().is_tripped() {
            self.safe_mode_state.mark_boot_healthy(now_unix_ms());
            report.safe_mode_save =
                match save_safe_mode_state_atomic(&self.safe_mode_path, &self.safe_mode_state) {
                    Ok(()) => {
                        self.healthy_boot_marked = true;
                        Outcome::Restored
                    }
                    Err(_) => Outcome::Failed("safe mode save failed"),
                };
        }
        if let Some(log) = &self.logger {
            let ok = report.restore.success() && report.safe_mode_save.success();
            let _ = log.log(
                if ok { "INFO" } else { "WARN" },
                "bootstrap",
                &format!("shutdown path={} success={ok} {report:?}", report.path),
            );
        }
        self.host.flush_cast_worker();
        if let Some(mut server) = self.ipc.take() {
            server.stop();
        }
        report
    }
}
