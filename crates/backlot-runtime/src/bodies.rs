//! Session-local proportion fits. The native skeleton owns the persistent layer.
//! Restore removes only our mask. Meshes, outfits and unrelated layers stay intact.
use super::*;
use backlot_bridge::{bones::SKEL_SPINE3, BODY_PROPORTION_CLIP_HASH, BODY_PROPORTION_MASK};

mod catalog;
mod favorite;
mod fitting;
mod inspect_ui;
mod package;
mod native_mesh;
pub(crate) mod native_assets;
mod test_actor;
use catalog::Preset;
pub(crate) use favorite::{Event, Save};

const ACTIONS: [&str; 25] = [
    "backlot.sys.bodies.next",
    "backlot.sys.bodies.player.apply",
    "backlot.sys.bodies.player.restore",
    "backlot.sys.bodies.npc.next",
    "backlot.sys.bodies.npc.apply",
    "backlot.sys.bodies.npc.restore",
    "backlot.sys.bodies.pair",
    "backlot.sys.bodies.save",
    "backlot.sys.bodies.recall",
    "backlot.sys.bodies.outfits.check",
    "backlot.sys.bodies.fitting.toggle",
    "backlot.sys.bodies.player.dress",
    "backlot.sys.bodies.npc.dress",
    "backlot.sys.bodies.player.remove_clothes",
    "backlot.sys.bodies.npc.remove_clothes",
    "backlot.sys.bodies.spawn.woman",
    "backlot.sys.bodies.spawn.man",
    "backlot.sys.bodies.spawn.remove",
    "backlot.sys.bodies.inspect",
    "backlot.sys.bodies.rotate",
    "backlot.sys.bodies.player.mesh",
    "backlot.sys.bodies.npc.mesh",
    "backlot.sys.bodies.player.mesh.restore",
    "backlot.sys.bodies.npc.mesh.restore",
    "backlot.sys.bodies.mesh.check",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub(super) handle: EntityHandle,
    seed: u64,
    model: u64,
    binding: Option<Binding>,
}

// The CPed address distinguishes recycled handles, and must never reach UI or logs.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Binding(u64);

impl std::fmt::Debug for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("bound")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FitState {
    Sent(TickId),
    Queued,
    Active,
    Waiting,
    RecoverySent(TickId),
    RecoveryFailed,
    RestorePending,
    RestoreFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fit {
    target: Target,
    choice: usize,
    state: FitState,
}

impl Target {
    pub(super) fn matches(self, a: &ActorSnapshot) -> bool {
        self.handle == a.handle && self.seed == a.actor_seed && self.model == a.archetype_hash
    }
}

#[derive(Debug)]
pub(super) struct Bodies {
    native: [native_mesh::Slot; 2],
    assets: native_assets::Assets,
    startup_matched: bool,
    view: inspect_ui::View,
    degrees: u16,
    presets: Vec<Preset>,
    choice: usize,
    npc: Option<Target>,
    // Player and selected NPC respectively. Only successful dispatches are tracked.
    fits: [Option<Fit>; 2],
    scratch: Vec<BonePoseOverride>,
    loaded: bool,
    favorite: favorite::Favorites,
    remove_on_apply: bool,
    body_logs: std::collections::VecDeque<Event>,
    test_actor: test_actor::OwnedActor,
    clothing: Box<[fitting::Clothing; 2]>,
}

impl Bodies {
    // The worker drains pending requests before exiting. Only teardown can grow its
    // queue to include every event retained after a busy lock or a full queue.
    pub(super) fn drain_logs_on_shutdown(
        &mut self,
        logger: &std::sync::Arc<StructuredFileLogger>,
        requests: &mut std::collections::VecDeque<WorkerRequest>,
    ) {
        requests.extend(self.body_logs.drain(..).map(|event| {
            WorkerRequest::SaveFit(Save::Event(logger.clone(), event))
        }));
    }
}

impl Default for Bodies {
    fn default() -> Self {
        Self {
            view: Default::default(),
            degrees: 0,
            presets: [
                ("Broad", [1.05, 1.02, 1.01]),
                ("Lean", [0.97, 0.96, 0.97]),
                ("Athletic", [1.02, 1.05, 1.04]),
            ]
            .into_iter()
            .map(|(name, scales)| Preset {
                package: None,
                error: None,
                name: name.into(),
                scales,
            })
            .collect(),
            choice: 0,
            npc: None,
            fits: [None; 2],
            scratch: Vec::with_capacity(5),
            loaded: false,
            favorite: favorite::Favorites::default(),
            remove_on_apply: false,
            body_logs: std::collections::VecDeque::with_capacity(32),
            test_actor: Default::default(),
            native: Default::default(),
            assets: Default::default(),
            startup_matched: false,
            clothing: Box::default(),
        }
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(super) fn load_bodies(&mut self, dir: &Path, skip: bool) {
        self.bodies.test_actor.disabled |= skip || self.safe_mode_active;
        // A host can reload packs from F4 or IPC. Only first startup may read meshes.
        if !self.bodies.loaded {
            // A safe startup also consumes the one startup opportunity. Never
            // defer heavy package verification to a later menu or IPC reload.
            self.bodies.loaded = true;
            if skip || self.safe_mode_active {
                return;
            }
            self.bodies.presets.extend(catalog::load(dir));
            self.bodies.favorite = favorite::Favorites::load(dir);
            let native = dir.join("native-bodies");
            self.bodies.assets = native_assets::load(dir, &native, &self.bodies.presets);
            self.bodies.startup_matched = self.last_backlot_paths.as_ref().is_some_and(|paths| {
                native_assets::startup::matches_install(
                    &paths.game_root, &native, &self.bodies.presets, &self.bodies.assets,
                )
            });
        }
    }

    fn fit_binding(&self, actor: EntityHandle) -> Option<Binding> {
        self.bridge
            .resolve_actor_native_binding(actor)
            .and_then(|(entity, _)| (entity != 0).then_some(Binding(entity)))
    }

    pub(super) fn fit_target(&self, a: &ActorSnapshot) -> Target {
        Target {
            handle: a.handle,
            seed: a.actor_seed,
            model: a.archetype_hash,
            binding: self.fit_binding(a.handle),
        }
    }

    pub(super) fn body_pair(&self) -> Option<[Target; 2]> {
        let pair = [
            self.fit_target(self.fit_actor(0)?),
            self.fit_target(self.fit_actor(1)?),
        ];
        pair.iter().all(|t| t.binding.is_some()).then_some(pair)
    }

    pub(super) fn pair_member_current(&self, target: Target, slot: usize) -> bool {
        // A missing snapshot, recycled handle or changed player must stop the
        // scene before the runner emits another command for this participant.
        self.main_snapshot.actors.iter().any(|a| {
            target.matches(a)
                && (a.handle == self.main_snapshot.player_handle) == (slot == 0)
                && target.binding.is_some()
                && target.binding == self.fit_binding(target.handle)
        })
    }

    pub(super) fn same_body_owner(&mut self, target: Target) -> Option<bool> {
        // A proven identity change outranks an equal (possibly reused) CPed address.
        // An omitted actor, in contrast, can still be released by its original owner.
        if let Some(actor) = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle.raw == target.handle.raw)
        {
            if actor.handle != target.handle
                || (actor.actor_seed != 0 && target.seed != actor.actor_seed)
                || (actor.archetype_hash != 0 && target.model != actor.archetype_hash)
            {
                if actor.handle == target.handle {
                    self.bridge.discard_actor_scene_state(target.handle);
                }
                return Some(false);
            }
            if actor.actor_seed == 0 || actor.archetype_hash == 0 {
                return None;
            }
        }
        self.bridge
            .actor_owner_matches(target.handle, target.binding?.0)
    }

    fn retained_actor(&self, slot: usize, target: Target) -> Option<&ActorSnapshot> {
        let player = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle)?;
        let actor = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| target.matches(a))?;
        if (slot == 0 && actor.handle != player.handle)
            || (slot == 1
                && (actor.handle.raw == player.handle.raw
                    || actor.flags.contains(ActorStateFlags::IS_PLAYER)))
            || actor
                .flags
                .intersects(ActorStateFlags::DEAD | ActorStateFlags::DOWNED)
            || actor.health_norm <= 0.0
            || !actor.health_norm.is_finite()
            || self.active_custom_bodies.contains_key(&actor.handle)
        {
            return None;
        }
        // Temporary rig loss while changing clothes must not revoke the selection.
        if let (Some(old), Some(now)) = (target.binding, self.fit_binding(target.handle)) {
            if old != now {
                return None;
            }
        }
        let d = player
            .root
            .position_vec3()
            .distance(actor.root.position_vec3());
        (d <= 8.0 || self.runner.is_actor_in_scene(actor.handle)).then_some(actor)
    }

    fn fit_ready(&self, handle: EntityHandle) -> bool {
        !self.leases.has_scope(handle, LeaseScope::Appearance)
            && !self.active_custom_bodies.contains_key(&handle)
    }

    fn fit_distance(&self, a: &ActorSnapshot) -> Option<f32> {
        let player = self
            .main_snapshot
            .actors
            .iter()
            .find(|p| p.handle == self.main_snapshot.player_handle && p.handle.is_valid())?;
        let d = player.root.position_vec3().distance(a.root.position_vec3());
        // Native falls back to a synthetic biped even on unrelated rigs.
        // Require measured bilateral hand and limb bones before fitting.
        let bones = self.main_snapshot.bones_for(a);
        (d <= 8.0
            && a.flags.contains(ActorStateFlags::BONES_LIVE_WORLD_SPACE)
            && [
                SKEL_SPINE3,
                SKEL_L_HAND,
                SKEL_R_HAND,
                SKEL_L_UPPER_ARM,
                SKEL_R_UPPER_ARM,
                SKEL_L_THIGH,
                SKEL_R_THIGH,
            ]
            .into_iter()
            .all(|id| bones.iter().any(|(bone, _)| *bone == id))
            && a.handle.is_valid()
            && a.handle.gen != 0
            && a.actor_seed != 0
            && a.archetype_hash != 0
            && a.health_norm > 0.0
            && a.health_norm.is_finite()
            && !a.flags.intersects(
                ActorStateFlags::DEAD | ActorStateFlags::DOWNED | ActorStateFlags::RAGDOLL,
            )
            && a.skeleton.arm_span_mm > 0
            && a.skeleton.pelvis_height_mm > 0
            && self.fit_ready(a.handle))
        .then_some(d)
    }

    fn fit_actor(&self, slot: usize) -> Option<&ActorSnapshot> {
        self.main_snapshot.actors.iter().find(|a| {
            let player = self.main_snapshot.player_handle;
            let selected = if slot == 0 {
                a.handle == player
            } else {
                a.handle.raw != player.raw
                    && !a.flags.contains(ActorStateFlags::IS_PLAYER)
                    && self.bodies.npc == Some(self.fit_target(a))
            };
            selected && self.fit_distance(a).is_some()
        })
    }

    fn next_fit_npc(&mut self) -> Result<(), &'static str> {
        if self.has_test_actor() {
            return Err("Remove the test actor first");
        }
        let previous = self.bodies.npc;
        let next = self
            .main_snapshot
            .actors
            .iter()
            .filter(|a| {
                a.handle.raw != self.main_snapshot.player_handle.raw
                    && !a.flags.contains(ActorStateFlags::IS_PLAYER)
            })
            .filter_map(|a| self.fit_distance(a).map(|d| (self.fit_target(a), d)))
            .min_by(|(a, da), (b, db)| {
                if let Some(prev) = previous {
                    let key = |t: &Target| (t.handle <= prev.handle, t.handle);
                    key(a).cmp(&key(b))
                } else {
                    let focus = self.main_snapshot.lock_on_target;
                    (Some(a.handle) != focus)
                        .cmp(&(Some(b.handle) != focus))
                        .then(da.total_cmp(db))
                        .then(a.handle.cmp(&b.handle))
                }
            })
            .map(|(t, _)| t);
        if next != previous {
            self.restore_native_mesh(1)?;
            self.restore_fit(1)?;
            self.invalidate_body_pair();
            self.bodies.npc = next;
        }
        next.map(|_| ()).ok_or("No eligible NPC within 8 m")
    }

    fn dispatch_fit(&mut self, actor: EntityHandle, choice: Option<usize>) -> bool {
        let mut overrides = std::mem::take(&mut self.bodies.scratch);
        overrides.clear();
        if let Some(choice) = choice {
            let [chest, arms, thighs] = self.bodies.presets[choice].scales;
            overrides.extend(
                [
                    (SKEL_SPINE3, chest),
                    (SKEL_L_UPPER_ARM, arms),
                    (SKEL_R_UPPER_ARM, arms),
                    (SKEL_L_THIGH, thighs),
                    (SKEL_R_THIGH, thighs),
                ]
                .into_iter()
                .map(|(bone_id, scale)| BonePoseOverride {
                    bone_id,
                    local_translation: None,
                    local_rotation: None,
                    local_scale: Some([scale.clamp(0.94, 1.06); 3]),
                    weight: 1.0,
                }),
            );
        }
        let cmd = StampedCommand {
            issued_tick: self.last_tick,
            command: SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash: BODY_PROPORTION_CLIP_HASH,
                bone_mask: BODY_PROPORTION_MASK,
                additive: false,
                weight: if overrides.is_empty() { 0.0 } else { 1.0 },
                overrides,
            },
        };
        // Reports accumulate across batches. Preserve earlier diagnostics without
        // attributing a previous refusal to this one-command dispatch.
        let prior = self.bridge.take_op_report();
        self.note_op_report(prior);
        let dropped = self
            .bridge
            .execute_commands(self.last_tick, std::slice::from_ref(&cmd));
        if let SceneCommand::ApplyBonePoseOverrides { overrides, .. } = cmd.command {
            self.bodies.scratch = overrides;
        }
        let report = self.bridge.take_op_report();
        self.note_op_report(report);
        // A release of an absent handle is counted as dropped after native
        // forgets the vanished actor. An op failure on a live actor is distinct.
        let retired = choice.is_none()
            && dropped != 0
            && !self.main_snapshot.actors.iter().any(|a| a.handle == actor);
        (dropped == 0 || retired)
            && !report.is_failed(BridgeOp::BonePoseOverrides)
            && !report.is_unsupported(BridgeOp::BonePoseOverrides)
    }

    fn apply_fit(&mut self, slot: usize) -> Result<(), &'static str> {
        let result = self.try_apply_fit(slot);
        if let Err(reason) = result {
            let actor = if slot == 0 {
                self.main_snapshot.player_handle
            } else {
                self.bodies.npc.map_or(EntityHandle::INVALID, |t| t.handle)
            };
            self.log_body_event(Event::new(
                "body_fit",
                ["Player rejected", "NPC rejected"][slot],
                reason,
                [actor, EntityHandle::INVALID],
                &self.bodies.presets[self.bodies.choice].name,
            ));
        }
        result
    }

    fn try_apply_fit(&mut self, slot: usize) -> Result<(), &'static str> {
        self.cancel_clothing(slot);
        if self.bodies.presets[self.bodies.choice].error.is_some() {
            return Err("Repair package and restart");
        }
        let caps = self.live_capabilities();
        if self.safe_mode_active
            || !caps.contains(Capability::GameCommands)
            || !caps.contains(Capability::SkeletonPose)
        {
            return Err("Skeleton pose unavailable");
        }
        let actor = self
            .fit_actor(slot)
            .map(|a| self.fit_target(a))
            .ok_or(if slot == 0 {
                "Player unavailable"
            } else {
                "Select a nearby NPC first"
            })?;
        if self.bodies.fits[slot].is_some_and(|fit| {
            fit.target != actor
                || matches!(
                    fit.state,
                    FitState::RestorePending | FitState::RestoreFailed
                )
        }) {
            self.restore_fit(slot)?;
        }
        let choice = self.bodies.choice;
        if !self.dispatch_fit(actor.handle, Some(choice)) {
            return Err("Bridge rejected fit");
        }
        let fit = Fit {
            target: actor,
            choice,
            state: FitState::Sent(self.last_tick),
        };
        self.bodies.fits[slot] = Some(fit);
        self.log_fit(slot, fit, "Apply");
        Ok(())
    }

    fn log_fit(&mut self, slot: usize, fit: Fit, result: &'static str) {
        self.log_body_event(Event::new(
            "body_fit",
            ["Player", "NPC"][slot],
            result,
            [fit.target.handle, EntityHandle::INVALID],
            &self.bodies.presets[fit.choice].name,
        ));
    }

    fn restore_fit(&mut self, slot: usize) -> Result<(), &'static str> {
        if let Err(reason) = self.dress_fit(slot) {
            if let Some(fit) = &mut self.bodies.fits[slot] {
                fit.state = FitState::RestorePending;
            }
            return Err(reason);
        }
        if let Some(mut fit) = self.bodies.fits[slot] {
            match self.same_body_owner(fit.target) {
                Some(false) => {
                    self.bodies.fits[slot] = None;
                    return Ok(());
                }
                None if fit.target.binding.is_some() => {
                    fit.state = FitState::RestorePending;
                    self.bodies.fits[slot] = Some(fit);
                    return Err("Waiting for actor ownership");
                }
                _ => {}
            }
            if !self.dispatch_fit(fit.target.handle, None) {
                fit.state = FitState::RestoreFailed;
                self.bodies.fits[slot] = Some(fit);
                return Err("Bridge rejected restore");
            }
            self.bodies.fits[slot] = None;
        }
        Ok(())
    }

    pub(super) fn release_bodies(&mut self) {
        self.bodies.remove_on_apply = false;
        for slot in 0..2 {
            for attempt in 1..=3 {
                self.bodies.clothing[slot].allow_teardown_attempt();
                let Err(reason) = self.restore_fit(slot) else {
                    break;
                };
                if attempt == 3 || !self.bodies.clothing[slot].has_snapshot() {
                    let title = if slot == 0 { "Player restore pending" } else { "NPC restore pending" };
                    self.log_msg("WARN", title, reason);
                    self.push_toast_warning(title, reason);
                    break;
                }
            }
        }
        self.bodies.npc = None;
        self.invalidate_body_pair();
    }

    pub(super) fn playback_recovery_pending(&self) -> bool {
        self.preview_recovery_pending()
            || self.bodies.native.iter().any(native_mesh::Slot::transitioning)
            || self.bodies.clothing.iter().any(fitting::Clothing::restoring)
            || self.bodies.fits.iter().flatten().any(|fit| {
                matches!(fit.state, FitState::RestorePending | FitState::RestoreFailed)
            })
    }

    pub(super) fn body_restore_pending(&self) -> bool {
        self.has_test_actor()
            || self.native_mesh_pending()
            || self.coat_restore_pending()
            || self.bodies.fits.iter().any(Option::is_some)
            || self.bodies.clothing.iter().any(fitting::Clothing::has_snapshot)
    }

    pub(super) fn forget_bodies(&mut self) {
        self.forget_preview_cleanup();
        self.bodies.native = Default::default();
        self.bodies.test_actor = test_actor::OwnedActor {
            disabled: true,
            ..Default::default()
        };
        self.bodies.remove_on_apply = false;
        *self.bodies.clothing = Default::default();
        self.bodies.fits = [None; 2];
        self.bodies.npc = None;
        self.invalidate_body_pair();
    }

    // Called under LiveBootstrapSession's confirmed gate after snapshot capture.
    // Allow one recovery per loss, including a replacement rig before the first
    // acknowledgement. Repeated menu actions can see the same pre-command snapshot.
    pub(super) fn reconcile_bodies(&mut self) {
        self.flush_body_logs();
        self.bodies.favorite.poll();
        self.validate_playing_pair();
        self.poll_native_meshes();
        for slot in 0..2 {
            let Some(mut fit) = self.bodies.fits[slot] else {
                continue;
            };
            let target = fit.target;
            if self.bodies.clothing[slot].retry_paused(self.last_tick) {
                if self.same_body_owner(target) == Some(false) {
                    self.bodies.clothing[slot] = Default::default();
                    self.clothing_result(slot, "Actor replaced");
                    self.bodies.fits[slot] = None;
                }
                continue;
            }
            if fit.state == FitState::RestorePending {
                let _ = self.restore_fit(slot);
                continue;
            }
            if fit.state == FitState::RestoreFailed {
                if !self.main_snapshot.actors.iter().any(|a| target.matches(a)) {
                    let _ = self.restore_fit(slot);
                }
                continue;
            }
            let Some(a) = self.retained_actor(slot, target) else {
                let _ = self.restore_fit(slot);
                continue;
            };
            if self.safe_mode_active || !self.live_capabilities().contains(Capability::SkeletonPose)
            {
                let _ = self.restore_fit(slot);
                continue;
            }
            if matches!(fit.state, FitState::Sent(t) | FitState::RecoverySent(t) if t == self.last_tick)
            {
                continue;
            }
            let prior = fit.state;
            fit.state = if a.flags.contains(ActorStateFlags::BODY_FIT_ACTIVE) {
                if a.flags.contains(ActorStateFlags::BODY_FIT_CONFIRMED) {
                    FitState::Active
                } else {
                    FitState::Queued
                }
            } else if target.binding.is_none()
                || matches!(
                    fit.state,
                    FitState::RecoverySent(_) | FitState::RecoveryFailed
                )
            {
                FitState::RecoveryFailed
            } else if self.fit_binding(target.handle) != target.binding
                || self.fit_distance(a).is_none()
                || !self.live_capabilities().contains(Capability::GameCommands)
            {
                FitState::Waiting
            } else if self.dispatch_fit(target.handle, Some(fit.choice)) {
                FitState::RecoverySent(self.last_tick)
            } else {
                FitState::RecoveryFailed
            };
            self.bodies.fits[slot] = Some(fit);
            if fit.state != prior && fit.state == FitState::Active {
                self.log_fit(slot, fit, "Worker confirmed");
            }
            self.reconcile_fitting(slot, fit);
        }
        if self
            .bodies
            .npc
            .is_some_and(|t| self.retained_actor(1, t).is_none())
        {
            self.bodies.npc = None;
            self.invalidate_body_pair();
        }
    }

    pub(super) fn register_bodies_tab(&mut self, owner_id: u64) {
        let tab_id_hash = hash_canonical_str("backlot.sys.bodies");
        if self
            .menu_host
            .register_tab(MenuTab {
                id_hash: tab_id_hash,
                owner_id,
                title: "Bodies".into(),
                priority: -99,
            })
            .is_err()
        {
            return;
        }
        let state = |slot: usize| {
            self.bodies.fits[slot].map_or_else(
                || "No fit".to_owned(),
                |fit| {
                    let status = match fit.state {
                        FitState::Sent(_) => "Requested",
                        FitState::Waiting => "Waiting",
                        FitState::RecoverySent(_) => "Recovering",
                        FitState::Queued => "Queued",
                        FitState::Active => "Scales written",
                        FitState::RecoveryFailed => "Failed - retry",
                        FitState::RestorePending => "Restore pending",
                        FitState::RestoreFailed => "Failed - restore",
                    };
                    format!("{}: {}", status, self.bodies.presets[fit.choice].name)
                },
            )
        };
        let npc = self.fit_actor(1).map_or_else(
            || "Select within 8 m".into(),
            |a| {
                format!(
                    "{}#{} / {:.1} m",
                    if Some(a.handle) == self.main_snapshot.lock_on_target {
                        "Focus "
                    } else {
                        ""
                    },
                    a.handle.raw,
                    self.fit_distance(a).unwrap_or_default()
                )
            },
        );
        let rows = [
            (
                "Next fit",
                self.bodies.presets[self.bodies.choice].name.clone(),
            ),
            ("Apply to player", state(0)),
            ("Restore player", "Clear fit".into()),
            ("Next NPC", npc),
            ("Apply to NPC", state(1)),
            ("Restore NPC", "Clear fit".into()),
            ("Use selected pair", "Preview / Swap".into()),
            ("Save player fit", self.bodies.favorite.status().into()),
            ("Recall player fit", self.bodies.favorite.label()),
            ("Check outfits", "Read only".into()),
            (
                "Remove clothing on Apply (Enter)",
                if self.bodies.remove_on_apply {
                    "ON - once"
                } else {
                    "OFF"
                }
                .into(),
            ),
            ("Dress player", self.bodies.clothing[0].label()),
            ("Dress NPC", self.bodies.clothing[1].label()),
            ("Remove player clothing", self.bodies.clothing[0].label()),
            ("Remove NPC clothing", self.bodies.clothing[1].label()),
            ("Spawn woman", "Adult test actor".into()),
            ("Spawn man", "Adult test actor".into()),
            ("Remove test actor", self.test_actor_label()),
            ("Inspect mesh", self.bodies.view.label().into()),
            ("Rotate mesh", format!("{} deg", self.bodies.degrees)),
            ("Apply player mesh", self.native_label(0)),
            ("Apply NPC mesh", self.native_label(1)),
            ("Restore player mesh", self.native_label(0)),
            ("Restore NPC mesh", self.native_label(1)),
            ("Check mesh assets", "Read only".into()),
        ];
        for (i, (label, value)) in rows.into_iter().enumerate() {
            if matches!(i, 20 | 21 | 24) && !self.native_package_available()
                || (22..24).contains(&i) && !self.bodies.native[i - 22].active()
            {
                continue;
            }
            if (18..20).contains(&i) && self.bodies.view == inspect_ui::View::Off {
                let preset = &self.bodies.presets[self.bodies.choice];
                if preset.package.is_none() && preset.error.is_none() {
                    continue;
                }
            }
            let id_hash = hash_canonical_str(ACTIONS[i]);
            if self
                .menu_host
                .register_item(MenuItem {
                    id_hash,
                    owner_id,
                    tab_id_hash,
                    label: label.into(),
                    value: MenuValue::Action,
                    priority: match i {
                        0 => 106,
                        24 => 105,
                        20 => 104,
                        21 => 103,
                        22 => 102,
                        23 => 101,
                        18 => 99,
                        19 => 98,
                        10 => 96,
                        13 => 95,
                        14 => 93,
                        2 => 81,
                        5 => 80,
                        15 => 87,
                        16 => 86,
                        17 => 85,
                        _ => 100 - 3 * i as i32,
                    },
                })
                .is_ok()
            {
                self.menu_host.set_item_value_label(id_hash, value);
            }
        }
        let selected = &self.bodies.presets[self.bodies.choice];
        let [chest, arms, thighs] = selected.scales.map(|s| (s.clamp(0.94, 1.06) - 1.) * 100.);
        let _ = self.menu_host.register_item(MenuItem {
            id_hash: hash_canonical_str("backlot.sys.bodies.mode"),
            owner_id,
            tab_id_hash,
            label: if self.native_package_available() || self.native_mesh_pending() {
                "Fit actions".into()
            } else {
                "Proportions only".into()
            },
            value: MenuValue::ReadOnly("No mesh swap".into()),
            priority: 99,
        });
        let _ = self.menu_host.register_item(MenuItem {
            id_hash: hash_canonical_str("backlot.sys.bodies.scales"),
            owner_id,
            tab_id_hash,
            label: "Chest / arms / thighs".into(),
            value: MenuValue::ReadOnly(format!("{chest:+.1}% / {arms:+.1}% / {thighs:+.1}%")),
            priority: 98,
        });
        let detail = if let Some(pkg) = &selected.package {
            Some((format!("Set #{}", &pkg.identity[..12]), pkg.summary.clone()))
        } else {
            selected
                .error
                .as_ref()
                .map(|e| ("Failed".to_owned(), e.clone()))
        };
        if let Some((label, value)) = detail {
            let _ = self.menu_host.register_item(MenuItem {
                id_hash: hash_canonical_str("backlot.sys.bodies.package"),
                owner_id,
                tab_id_hash,
                label,
                value: MenuValue::ReadOnly(value),
                priority: 75,
            });
        }
    }

    fn check_outfits(&mut self, gate: &backlot_bridge::SafetyGate) -> Option<String> {
        if self.safe_mode_active || !gate.is_confirmed() {
            return None;
        }
        let player = self.main_snapshot.player_handle;
        let player = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == player)
            .map(|a| a.handle);
        let npc = self.bodies.npc.and_then(|target| {
            self.retained_actor(1, target)
                .filter(|a| self.fit_target(a) == target)
                .map(|a| a.handle)
        });
        let mut slots = |actor: Option<EntityHandle>, roles: [&'static str; 2]| {
            let Some(handle) = actor.filter(|h| h.is_valid() && h.gen != 0 && gate.is_confirmed()) else {
                return String::new();
            };
            let capture = match self.bridge.rendered_body_slots(handle) {
                Ok(c) if gate.is_confirmed() => c,
                Ok(_) | Err("unsupported") => return String::new(),
                Err(reason) => return format!(", slots {reason}"),
            };
            let mut status = String::with_capacity(13);
            status.push_str(", slots");
            for (role, label, slot) in [(roles[0], "U", capture.upper), (roles[1], "L", capture.lower)] {
                status.push(' ');
                status.push_str(label);
                let (legend, hashes) = if let Some(s) = slot {
                    status.push('+');
                    ("model/category/drawable/albedo/normal/material (hex)",
                        format!("{:08X}/{:08X}/{:08X}/{:08X}/{:08X}/{:08X}",
                            capture.model, s.category, s.drawable, s.albedo, s.normal, s.material))
                } else {
                    status.push('-');
                    ("absent, model (hex)", format!("{:08X}", capture.model))
                };
                self.log_body_event(Event::new("outfit_capture", role, legend,
                    [handle, EntityHandle::INVALID], &hashes));
            }
            status
        };
        let player_slots = slots(player, ["Player upper", "Player lower"]);
        let npc_slots = slots(npc, ["NPC upper", "NPC lower"]);

        let probe = |actor: Option<EntityHandle>| {
            let Some(handle) = actor.filter(|h| h.is_valid() && h.gen != 0 && gate.is_confirmed()) else {
                return "unavailable".to_owned();
            };
            match self.bridge.probe_outfit_capture(handle, true) {
                Err(reason) => reason.to_owned(),
                Ok(count) => {
                    let available = gate.is_confirmed()
                        .then(|| self.bridge.capture_exact_outfit(handle))
                        .flatten()
                        .filter(|(owner, _)| *owner != 0 && gate.is_confirmed())
                        .and_then(|(owner, _)| self.bridge.fitting_clothing_count(handle, owner));
                    match available {
                        Some(n) => format!("{count}, {n} removable"),
                        None => format!("{count}, no exact restore"),
                    }
                }
            }
        };
        let player = probe(player);
        let npc = if self.bodies.npc.is_some() {
            probe(npc)
        } else {
            "not selected".into()
        };
        Some(format!("Player {player}{player_slots}, NPC {npc}{npc_slots}. No changes."))
    }

    pub(super) fn handle_bodies_action(&mut self, item: u64) -> bool {
        let Some(i) = ACTIONS
            .iter()
            .position(|key| hash_canonical_str(key) == item)
        else {
            return false;
        };
        if i == 24 {
            let result = self.check_mesh_registration(backlot_native::safety_gate::global_safety_gate());
            self.push_toast_info("Mesh assets", result);
            return true;
        }
        if i >= 20 {
            self.native_action(i - 20, backlot_native::safety_gate::global_safety_gate());
            return true;
        }
        if i >= 18 {
            self.inspect_action(i == 19);
            return true;
        }
        // Bypass reconciliation: even a pending fit restore must not run on a read-only check.
        if i == 9 {
            if let Some(message) =
                self.check_outfits(backlot_native::safety_gate::global_safety_gate())
            {
                self.log_msg("INFO", "outfit_capture", &message);
                self.push_toast_info("Outfit components", message);
            } else {
                self.push_toast_warning("Outfits", "Unavailable. No changes.");
            }
            return true;
        }
        // A new Apply, Restore, Recall or Dress supersedes the pending request
        // even if its confirmation arrived in this very snapshot.
        match i {
            1 | 2 | 8 | 11 => self.cancel_clothing(0),
            3..=5 | 12 => self.cancel_clothing(1),
            _ => {}
        }
        self.reconcile_bodies();
        let clothing_requested = self.bodies.remove_on_apply && matches!(i, 1 | 4);
        let result = match i {
            0 => {
                self.bodies.choice = (self.bodies.choice + 1) % self.bodies.presets.len();
                Ok(())
            }
            3 => self.next_fit_npc(),
            6 => self.select_body_pair(),
            7 => self.save_player_fit(),
            8 => {
                self.bodies.remove_on_apply = false;
                self.recall_player_fit()
            }
            1 | 4 => self.manual_fit(i / 3),
            10 => {
                self.bodies.remove_on_apply = !self.bodies.remove_on_apply;
                let state = if self.bodies.remove_on_apply {
                    "ON"
                } else {
                    "OFF"
                };
                self.log_clothing("Next Apply", state);
                Ok(())
            }
            11 | 12 => self.dress_fit(i - 11),
            13 | 14 => self.remove_confirmed_clothing(i - 13),
            15 | 16 => self.spawn_test_actor(i == 15),
            17 => self.remove_test_actor(),
            _ => self.restore_fit(i / 3),
        };
        match result {
            Err(reason) => self.push_toast_warning("Bodies", reason),
            Ok(()) if i == 7 => self.push_toast_info("Bodies", "Saving player fit across saves"),
            Ok(()) if !clothing_requested && matches!(i, 1 | 4 | 8) => {
                self.push_toast_info("Bodies", "Proportion fit sent")
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::{mock::MockObstacle, MockBridge, ObstacleKind};

    fn fixture() -> (RuntimeHost<MockBridge>, EntityHandle, EntityHandle) {
        fixture_with_packs(&[])
    }

    fn fixture_with_packs(
        packs: &[PackManifest],
    ) -> (RuntimeHost<MockBridge>, EntityHandle, EntityHandle) {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        bridge.set_terrain_slope_deg(4.0);
        bridge.set_world_perception_enabled(true);
        bridge.add_mock_obstacle(MockObstacle::new(
            ObstacleKind::Wall,
            [0.0, 3.0, 1.5],
            [3.0, 0.1, 1.5],
        ));
        let mut spawn = |seed, x| {
            let handle = bridge.spawn_actor(
                seed,
                TransformPod {
                    position: [x, 0.0, 0.0],
                    ..TransformPod::IDENTITY
                },
                SkeletonMetrics::preset_average(),
                seed == 1,
            );
            let mut flags = ActorStateFlags::BONES_LIVE_WORLD_SPACE;
            flags.set(ActorStateFlags::IS_PLAYER, seed == 1);
            assert!(bridge.set_actor_flags(handle, flags));
            bridge.set_actor_native_binding(handle, 100 + seed, 1);
            handle
        };
        let player = spawn(1, 0.0);
        spawn(2, 3.0);
        let npc = spawn(3, 1.0);
        let mut host = RuntimeHost::new(bridge, packs);
        assert!(host.guarded_tick(1));
        host.sync_builtin_system_tabs();
        (host, player, npc)
    }

    #[test]
    fn independent_scale_layers_and_cleanup() {
        let (mut host, player, npc) = fixture();
        for i in [1, 0, 3, 4] {
            host.handle_builtin_system_action(hash_canonical_str(ACTIONS[i]));
        }
        for (actor, chest) in [(player, 1.05), (npc, 0.97)] {
            let poses = host.bridge.last_pose_overrides(actor).unwrap();
            assert_eq!(poses.len(), 5);
            assert_eq!(poses[0].bone_id, SKEL_SPINE3);
            assert_eq!(poses[0].local_scale, Some([chest; 3]));
            assert!(poses.iter().all(|p| p.local_translation.is_none()
                && p.local_rotation.is_none()
                && p.weight == 1.0));
        }
        assert!(host.guarded_tick(2));
        assert_eq!(host.bridge.pose_override_apply_count(), 2);
        host.handle_builtin_system_action(hash_canonical_str(ACTIONS[5]));
        assert!(host.bridge.last_pose_overrides(npc).is_none());
        assert!(host.bridge.last_pose_overrides(player).is_some());
        host.apply_fit(1).unwrap();
        host.next_fit_npc().unwrap();
        assert!(host.bridge.last_pose_overrides(npc).is_none());
        host.prepare_for_save_or_load(3);
        assert!(host.bridge.last_pose_overrides(player).is_none());
        assert!(host.bodies.npc.is_none());
    }

    #[test]
    fn stale_selection_and_rejected_dispatch_never_fall_back() {
        let (mut host, player, npc) = fixture();
        host.next_fit_npc().unwrap();
        host.apply_fit(1).unwrap();
        host.main_snapshot
            .actors
            .iter_mut()
            .find(|a| a.handle == npc)
            .unwrap()
            .actor_seed += 1;
        host.handle_builtin_system_action(hash_canonical_str(ACTIONS[4]));
        assert!(host.bodies.npc.is_none());
        assert!(host.bridge.last_pose_overrides(npc).is_none());
        assert!(host.bridge.last_pose_overrides(player).is_none());
        host.next_fit_npc().unwrap();
        assert!(host.bridge.despawn_actor(npc));
        assert!(host.apply_fit(1).is_err());
        assert!(host.bodies.fits[1].is_none());
        host.bridge.set_capability(Capability::SkeletonPose, false);
        assert!(host.apply_fit(0).is_err());
        assert_eq!(host.bridge.pose_override_apply_count(), 1);
    }

    #[test]
    fn leaving_range_releases_only_the_npc() {
        let (mut host, player, npc) = fixture();
        host.next_fit_npc().unwrap();
        host.apply_fit(0).unwrap();
        host.apply_fit(1).unwrap();
        host.main_snapshot
            .actors
            .iter_mut()
            .find(|a| a.handle == npc)
            .unwrap()
            .root
            .position[0] = 9.0;
        host.reconcile_bodies();
        assert!(host.bodies.npc.is_none());
        assert!(host.bridge.last_pose_overrides(npc).is_none());
        assert!(host.bridge.last_pose_overrides(player).is_some());
    }

    #[test]
    fn safety_halt_forgets_without_sending_restore() {
        let (mut host, player, _) = fixture();
        host.apply_fit(0).unwrap();
        host.halt_without_native_output(2);
        assert_eq!(host.bodies.fits, [None; 2]);
        assert!(host.bridge.last_pose_overrides(player).is_some());
    }

    #[test]
    fn focused_selection_is_explicit_and_requires_live_biped_bones() {
        let (mut host, player, near) = fixture();
        let far = host
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle != player && a.handle != near)
            .unwrap()
            .handle;
        host.main_snapshot.lock_on_target = Some(far);
        host.next_fit_npc().unwrap();
        assert_eq!(host.fit_actor(1).unwrap().handle, far);
        host.main_snapshot.lock_on_target = Some(near);
        host.reconcile_bodies();
        assert_eq!(host.fit_actor(1).unwrap().handle, far);
        let actor = host
            .main_snapshot
            .actors
            .iter_mut()
            .find(|a| a.handle == far)
            .unwrap();
        actor.flags.insert(ActorStateFlags::RAGDOLL);
        host.reconcile_bodies();
        assert!(host.apply_fit(1).is_err());
        let actor = host
            .main_snapshot
            .actors
            .iter_mut()
            .find(|a| a.handle == near)
            .unwrap();
        actor.flags.remove(ActorStateFlags::BONES_LIVE_WORLD_SPACE);
        assert!(host.next_fit_npc().is_err());
        let actor = host
            .main_snapshot
            .actors
            .iter_mut()
            .find(|a| a.handle == near)
            .unwrap();
        actor.flags.insert(ActorStateFlags::BONES_LIVE_WORLD_SPACE);
        actor.bone_slice.1 = 2;
        assert!(host.next_fit_npc().is_err());
    }

    #[test]
    fn f4_draws_all_action_values() {
        let (mut host, _, npc) = fixture();
        host.menu_host.set_open(true);
        host.ui_ctrl.drawer.selected_tab = host
            .menu_host
            .tabs()
            .iter()
            .position(|t| t.title == "Bodies")
            .unwrap();
        for i in [1, 0, 3, 4] {
            host.handle_builtin_system_action(hash_canonical_str(ACTIONS[i]));
        }
        let list = host.build_overlay_draw_list(1, None, 1920, 1080);
        for label in [
            "Next fit: [RUN | Lean]",
            "Proportions only: No mesh swap",
            "Chest / arms / thighs: -3.0% / -4.0% / -3.0%",
            "Apply to player: [RUN | Requested: Broad]",
            &format!("Next NPC: [RUN | #{} / 1.0 m]", npc.raw),
            "Apply to NPC: [RUN | Requested: Lean]",
            "Spawn woman: [RUN | Adult test actor]",
            "Remove clothing on Apply (Enter): [RUN | OFF]",
            "Remove player clothing: [RUN | No changes]",
            "Remove NPC clothing: [RUN | No changes]",
        ] {
            assert!(
                list.commands.iter().any(|command| matches!(command,
                    backlot_native::OverlayCommand::Text { text, .. } if text.contains(label)
                )),
                "missing {label}"
            );
        }
        host.ui_ctrl.drawer.scroll_offset = 8;
        let list = host.build_overlay_draw_list(1, None, 1920, 1080);
        for label in [
            "Spawn man: [RUN | Adult test actor]",
            "Remove test actor: [RUN | None]",
        ] {
            assert!(list.commands.iter().any(|command| matches!(command,
                backlot_native::OverlayCommand::Text { text, .. } if text.contains(label)
            )), "missing {label}");
        }
        host.ui_ctrl.drawer.scroll_offset = 10;
        let list = host.build_overlay_draw_list(1, None, 1920, 1080);
        for label in [
            "Use selected pair: [RUN | Preview / Swap]",
            "Restore player: [RUN | Clear fit]",
            "Restore NPC: [RUN | Clear fit]",
            "Save player fit: [RUN | All saves]",
            "Dress player: [RUN | No changes]",
            "Dress NPC: [RUN | No changes]",
        ] {
            assert!(list.commands.iter().any(|command| matches!(command,
                backlot_native::OverlayCommand::Text { text, .. } if text.contains(label)
            )), "missing {label}");
        }
        assert!(list.commands.iter().any(|command| matches!(command,
            backlot_native::OverlayCommand::Text { text, .. }
                if text.contains("Recall player fit: [RUN | None]")
        )));
        assert!(list.commands.iter().any(|command| matches!(command,
            backlot_native::OverlayCommand::Text { text, .. }
                if text.contains("Check outfits: [RUN | Read only]")
        )));
    }

    #[test]
    fn zero_dropped_does_not_hide_failed_or_unsupported_pose_ops() {
        use backlot_bridge::{
            AnimDictHash, AnimDictStatus, BridgeCapabilities, OpOutcome, SurfaceHit,
        };

        #[derive(Debug)]
        struct RefusingBridge(MockBridge, OpReport, OpOutcome);

        impl GameBridge for RefusingBridge {
            fn capabilities(&self) -> BridgeCapabilities {
                self.0.capabilities()
            }
            fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
                self.0.capture_snapshot(tick, out);
            }
            fn execute_commands(&mut self, _: TickId, _: &[StampedCommand]) -> u32 {
                self.1.record(BridgeOp::BonePoseOverrides, self.2);
                0
            }
            fn take_op_report(&mut self) -> OpReport {
                self.1.take()
            }
            fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
                self.0.anim_dict_status(dict)
            }
            fn raycast_surface(
                &self,
                _: [f32; 3],
                _: [f32; 3],
                _: f32,
                _: &[EntityHandle],
            ) -> Option<SurfaceHit> {
                None
            }
        }

        let mut bridge = MockBridge::default();
        let player = bridge.spawn_actor(
            1,
            TransformPod::IDENTITY,
            SkeletonMetrics::preset_average(),
            true,
        );
        bridge.set_actor_flags(
            player,
            ActorStateFlags::IS_PLAYER | ActorStateFlags::BONES_LIVE_WORLD_SPACE,
        );
        let mut host = RuntimeHost::new(
            RefusingBridge(bridge, OpReport::EMPTY, OpOutcome::Failed),
            &[],
        );
        host.bridge.capture_snapshot(1, &mut host.main_snapshot);
        assert!(host.apply_fit(0).is_err());
        assert!(host.reported_ops().is_failed(BridgeOp::BonePoseOverrides));
        assert!(host.bodies.fits[0].is_none());
        host.bridge.2 = OpOutcome::Unsupported;
        assert!(host.apply_fit(0).is_err());
        assert!(host
            .reported_ops()
            .is_unsupported(BridgeOp::BonePoseOverrides));
        assert!(host.bodies.fits[0].is_none());
        host.bridge.1 = OpReport::unsupported(BridgeOp::BonePoseOverrides);
        host.bridge.2 = OpOutcome::Applied;
        host.apply_fit(0).unwrap();
        host.bridge.2 = OpOutcome::Failed;
        assert!(host.restore_fit(0).is_err());
        host.release_bodies();
        assert_eq!(host.bodies.fits[0].unwrap().state, FitState::RestoreFailed);
        host.bridge.2 = OpOutcome::Applied;
        host.restore_fit(0).unwrap();
        assert!(host.bodies.fits[0].is_none());
    }

    #[test]
    fn outfit_check_does_nothing_before_single_player_confirmation() {
        let (mut host, _, _) = fixture();
        host.next_fit_npc().unwrap();
        host.apply_fit(0).unwrap();
        let fits = host.bodies.fits;
        let gate = backlot_bridge::SafetyGate::new(1);
        assert!(!gate.is_confirmed());
        assert_eq!(host.check_outfits(&gate), None);
        assert_eq!(host.bodies.fits, fits);
    }

    #[test]
    fn queued_fit_waits_for_worker_without_resending_and_clears_on_restore() {
        let (mut host, player, _) = fixture();
        host.apply_fit(0).unwrap();
        let queued = ActorStateFlags::IS_PLAYER
            | ActorStateFlags::BONES_LIVE_WORLD_SPACE
            | ActorStateFlags::BODY_FIT_ACTIVE;
        assert!(host.bridge.set_actor_flags(player, queued));
        for tick in 2..=4 {
            assert!(host.guarded_tick(tick));
            assert_eq!(host.bodies.fits[0].unwrap().state, FitState::Queued);
        }
        assert!(host
            .bridge
            .set_actor_flags(player, queued | ActorStateFlags::BODY_FIT_CONFIRMED));
        assert!(host.guarded_tick(5));
        assert_eq!(host.bodies.fits[0].unwrap().state, FitState::Active);
        host.restore_fit(0).unwrap();
        assert!(host.guarded_tick(6));
        assert!(host.bodies.fits[0].is_none());
        assert!(!host
            .fit_actor(0)
            .unwrap()
            .flags
            .intersects(ActorStateFlags::BODY_FIT_ACTIVE | ActorStateFlags::BODY_FIT_CONFIRMED));
    }

    #[test]
    fn fit_recovers_once_after_outfit_change_only_on_original_actor() {
        let (mut host, _, npc) = fixture();
        host.next_fit_npc().unwrap();
        host.apply_fit(1).unwrap();
        assert!(host.guarded_tick(2));
        assert_eq!(host.bodies.fits[1].unwrap().state, FitState::Active);
        let lease = host
            .leases
            .acquire(
                npc,
                17,
                LeaseScope::Appearance,
                1,
                None,
                EmergencyReleaseMask::default(),
                &mut host.pending_init_cmds,
            )
            .unwrap();
        host.bridge.set_actor_native_binding(npc, 103, 999);
        assert!(host.dispatch_fit(npc, None));
        assert!(host.guarded_tick(3));
        assert_eq!(host.bridge.pose_override_apply_count(), 1);
        assert!(host.leases.release(lease, &mut host.pending_init_cmds));
        assert!(host.guarded_tick(4));
        assert_eq!(host.bridge.pose_override_apply_count(), 2);
        // Stale pre-dispatch snapshot does not trigger another attempt.
        host.reconcile_bodies();
        assert_eq!(host.bridge.pose_override_apply_count(), 2);
        assert!(host.guarded_tick(5));
        assert_eq!(host.bodies.fits[1].unwrap().state, FitState::Active);
        host.bridge.set_actor_native_binding(npc, 997, 999);
        assert!(host.guarded_tick(6));
        assert!(host.bodies.npc.is_none());
        assert!(host.bodies.fits[1].is_none());
        assert_eq!(host.bridge.pose_override_apply_count(), 2);
    }

    fn preview_fixture() -> (RuntimeHost<MockBridge>, EntityHandle, EntityHandle) {
        preview_fixture_with_origin(false)
    }

    fn preview_fixture_with_origin(
        shared: bool,
    ) -> (RuntimeHost<MockBridge>, EntityHandle, EntityHandle) {
        configured_preview(shared, false, false)
    }

    fn configured_preview(
        shared: bool,
        adult: bool,
        coats: bool,
    ) -> (RuntimeHost<MockBridge>, EntityHandle, EntityHandle) {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
        let mut pack = backlot_stage::parse_manifest_toml(
            &std::fs::read_to_string(base.join("manifest.toml")).unwrap(),
        )
        .unwrap();
        pack.scenes[0].nodes[0].looping = false;
        if adult {
            pack.pack.content_rating = backlot_stage::manifest::ContentRating::Mature;
            pack.scenes[0].content_rating = backlot_stage::manifest::ContentRating::Mature;
            pack.scenes[0].tags.push("adult".into());
        }
        if coats {
            pack.scenes[0].tags.push("temporary_coats".into());
        }
        if shared {
            let mask = pack.bone_masks.remove("full_body_locomotion").unwrap();
            pack.bone_masks
                .insert("shared_origin_full_body".into(), mask);
            let scene = &mut pack.scenes[0];
            scene.tags.push("shared_origin".into());
            scene.approach.pair_align_facing = false;
            for clip in &mut scene.nodes[0].clips {
                clip.anim_dict.clear();
                clip.anim_clip.clear();
                clip.bone_mask = "shared_origin_full_body".into();
            }
            pack.validate().unwrap();
        }
        let (mut host, player, npc) = selected_preview(&base, &pack);
        if shared {
            // Convert the looping tonic demo to a single take in this fixture only.
            use backlot_stage::BclipFlags;
            let lib = host.bclip_library_mut();
            for binding in &pack.scenes[0].nodes[0].clips {
                let path = binding.bclip_path.as_deref().unwrap();
                let mut clip = (**lib.get(&format!("{}:{path}", pack.pack.id)).unwrap()).clone();
                clip.header.flags = BclipFlags::from_bits_raw(
                    clip.header.flags.bits() & !BclipFlags::LOOPING.bits(),
                );
                // The tonic demo uses local pelvis tracks. Give its target a
                // distinct origin so this fixture is a valid shared take.
                if binding.role == "target" {
                    let pelvis = clip.tracks.iter_mut()
                        .find(|t| t.bone_id == backlot_bridge::bones::SKEL_PELVIS).unwrap();
                    for t in pelvis.translations.as_mut().unwrap() {
                        t[1] += 0.3;
                    }
                }
                lib.insert_for_pack(&pack.pack.id, path, std::sync::Arc::new(clip));
            }
        }
        (host, player, npc)
    }

    fn selected_preview(
        base: &Path,
        pack: &PackManifest,
    ) -> (RuntimeHost<MockBridge>, EntityHandle, EntityHandle) {
        let (mut host, player, npc) = fixture_with_packs(std::slice::from_ref(pack));
        host.runner.admission = backlot_stage::admission::Admission::development(true, vec![0x1000], vec![]);
        host.ui_ctrl.drawer.search_query = "selected pair".to_owned();
        let loaded = host
            .bclip_library_mut()
            .load_dir_for_pack(&pack.pack.id, base, "clips")
            .unwrap();
        assert!(loaded >= 2);
        for i in [1, 0, 3, 4, 6] {
            host.menu_host
                .activate_item(hash_canonical_str(ACTIONS[i]))
                .unwrap();
        }
        assert!(host.guarded_tick(2));
        assert_eq!(
            host.menu_host.tabs()[host.ui_ctrl.drawer.selected_tab].title,
            "Preview"
        );
        (host, player, npc)
    }

    #[test]
    #[ignore = "requires BACKLOT_PRIVATE_SCENE_PACK pointing to a local paired import"]
    fn private_scene_pack_plays_both_selected_fits_and_releases_cast() {
        let base =
            std::path::PathBuf::from(std::env::var_os("BACKLOT_PRIVATE_SCENE_PACK").unwrap());
        let pack = backlot_stage::parse_manifest_toml(
            &std::fs::read_to_string(base.join("manifest.toml")).unwrap(),
        )
        .unwrap();
        assert_eq!(pack.scenes.len(), 1);
        let scene = &pack.scenes[0];
        assert!(scene.tags.iter().any(|tag| tag == "shared_origin"));
        assert_eq!(scene.nodes.len(), 1);
        assert!(!scene.nodes[0].looping);
        let frames = (scene.nodes[0].duration_sec * 60.0).ceil() as u64;
        let (mut host, player, npc) = selected_preview(&base, &pack);
        let selected = host.body_pair().unwrap();
        let mut expected = [host.bodies.presets[0].scales, host.bodies.presets[1].scales];
        for (slot, key) in ["BACKLOT_HIMBO_BODY", "BACKLOT_UBE_BODY"]
            .into_iter()
            .enumerate()
        {
            if let Some(path) = std::env::var_os(key) {
                let mesh = backlot_stage::BodyMeshAsset::load_from_file(Path::new(&path)).unwrap();
                let scales = catalog::fit(&mesh).expect(key);
                expected[slot] = scales;
                host.bodies.choice = host.bodies.presets.len();
                host.bodies.presets.push(Preset {
                    package: None,
                    error: None,
                    name: key.into(),
                    scales,
                });
                host.apply_fit(slot).unwrap();
            }
        }
        let check_fits = |h: &RuntimeHost<MockBridge>| {
            for (actor, [chest, arms, thighs]) in [player, npc].into_iter().zip(expected) {
                let layers = h.bridge.actor_pose_override_layers(actor).unwrap();
                let (_, weight, poses) = &layers[&BODY_PROPORTION_MASK];
                assert_eq!(*weight, 1.0);
                assert_eq!(poses.len(), 5);
                for (pose, scale) in poses.iter().zip([chest, arms, arms, thighs, thighs]) {
                    assert_eq!(pose.local_scale, Some([scale; 3]));
                }
            }
        };
        let outfits = |h: &RuntimeHost<MockBridge>| {
            [player, npc].map(|actor| {
                let a = h
                    .main_snapshot
                    .actors
                    .iter()
                    .find(|a| a.handle == actor)
                    .unwrap();
                (a.outfit_hash, a.wearables)
            })
        };
        let before = outfits(&host);
        let mask = hash_canonical_str("shared_origin_full_body");
        let mut tick = 2;
        for cancel in [true, false] {
            host.menu_host
                .activate_item(hash_canonical_str("backlot.sys.preview.play"))
                .unwrap();
            let mut posed = 0;
            for _ in 0..frames + 300 {
                tick += 1;
                assert!(host.guarded_tick(tick));
                check_fits(&host);
                assert_eq!(outfits(&host), before);
                let Some(id) = host.preview_instance() else {
                    break;
                };
                let active = host.runner.active_scene(id).unwrap();
                assert_eq!(active.role_bindings["initiator"], player);
                assert_eq!(active.role_bindings["target"], npc);
                if [player, npc].iter().all(|&actor| {
                    host.bridge
                        .actor_pose_override_layers(actor)
                        .unwrap()
                        .get(&mask)
                        .is_some_and(|(_, w, poses)| *w > 0.0 && !poses.is_empty())
                }) {
                    assert_eq!(host.bridge.ai_locked_count(), 2);
                    posed += 1;
                    if cancel {
                        host.menu_host
                            .activate_item(hash_canonical_str("backlot.sys.preview.cancel"))
                            .unwrap();
                        tick += 1;
                        assert!(host.guarded_tick(tick));
                        break;
                    }
                }
            }
            assert!(
                posed > 0 && (cancel || posed + 2 >= frames),
                "posed {posed}/{frames}"
            );
            assert!(host.preview_instance().is_none());
            tick += 1;
            assert!(host.guarded_tick(tick));
            assert_eq!(host.leases.active_count(), 0);
            assert_eq!(host.bridge.ai_locked_count(), 0);
            assert_eq!(host.bridge.unclosed_appearance_snapshots(), 0);
            assert_eq!(outfits(&host), before);
            assert_eq!(host.body_pair(), Some(selected));
            check_fits(&host);
            for actor in [player, npc] {
                let layers = host.bridge.actor_pose_override_layers(actor).unwrap();
                assert!(!layers.contains_key(&mask));
            }
        }
    }

    fn mock_outfit(id: u64) -> (u64, backlot_bridge::bridge::ExactOutfit) {
        use backlot_bridge::bridge::{ExactComponent, ExactOutfit};
        let mut outfit = ExactOutfit {
            model: 0x1000,
            count: 2,
            ..Default::default()
        };
        for (i, e) in outfit.components[..2].iter_mut().enumerate() {
            *e = ExactComponent {
                component_hash: 100 + i as u32,
                category_hash: 1 + i as u32,
                wearable_state_hash: id as u32,
                tint0: -(id as i32),
                layer_order: i as u16,
                ..Default::default()
            };
        }
        (id, outfit)
    }

    fn fitting_action(h: &mut RuntimeHost<MockBridge>, index: usize) {
        assert!(h.handle_bodies_action(hash_canonical_str(ACTIONS[index])));
    }

    #[test]
    fn fitting_check_reports_removable_count_without_changing_outfit() {
        let (mut h, p, _) = fixture();
        h.bridge.set_exact_outfit(p, Some(mock_outfit(1)), 0);
        h.next_fit_npc().unwrap();
        let gate = backlot_bridge::SafetyGate::new(1);
        gate.observe(backlot_bridge::SessionProbe::SinglePlayer, false);
        assert_eq!(
            h.check_outfits(&gate).as_deref(),
            Some("Player 2, 1 removable, NPC unavailable. No changes.")
        );
        assert_eq!(h.bridge.capture_exact_outfit(p), Some(mock_outfit(1)));
    }

    #[test]
    fn fitting_manual_removal_requires_confirmation_and_dress_is_idempotent() {
        let (mut h, p, n) = fixture();
        for (actor, id) in [(p, 1), (n, 2)] {
            h.bridge.set_exact_outfit(actor, Some(mock_outfit(id)), 0);
        }
        for i in [3, 1, 4, 13, 14] {
            fitting_action(&mut h, i);
        }
        assert!(h.guarded_tick(2));
        let applies = h.bridge.pose_override_apply_count();
        for (slot, actor, id) in [(0, p, 1), (1, n, 2)] {
            assert_eq!(h.bridge.capture_exact_outfit(actor), Some(mock_outfit(id)));
            assert_eq!(h.bodies.clothing[slot].label(), "Fit unconfirmed");
            fitting_action(&mut h, 13 + slot);
            assert_eq!(h.bridge.capture_exact_outfit(actor).unwrap().1.count, 1);
            assert_eq!(h.bodies.clothing[slot].label(), "1 removed");
            fitting_action(&mut h, 11 + slot);
            fitting_action(&mut h, 11 + slot);
            assert_eq!(h.bridge.capture_exact_outfit(actor), Some(mock_outfit(id)));
            assert_eq!(h.bodies.clothing[slot].label(), "Restored");
        }
        assert_eq!(h.bridge.pose_override_apply_count(), applies);
    }

    #[test]
    fn body_logs_drain_in_order_on_drop_after_full_worker_queue() {
        let (mut host, _, _) = fixture();
        let dir = std::env::temp_dir().join(format!("backlot-fit-drain-{}", std::process::id()));
        let logger = std::sync::Arc::new(StructuredFileLogger::new(&dir, 16384).unwrap());
        host.set_logger(logger.clone());
        let worker = host.worker_shared.clone();
        {
            // Hold the worker off while saturating its regular queue and exercising
            // the producer's nonblocking fallback. No further tick will run.
            let mut ctrl = worker.control.lock().unwrap();
            assert_eq!(ctrl.pending_requests.capacity(), 4);
            for label in ["one", "two", "three", "four"] {
                let event = Event::new("fitting_clothes", "Player", label, [EntityHandle::INVALID; 2], "");
                ctrl.pending_requests.push_back(WorkerRequest::SaveFit(
                    Save::Event(logger.clone(), event),
                ));
            }
            host.log_clothing("Player", "five");
            host.log_clothing("Player", "six");
            assert_eq!(ctrl.pending_requests.len(), 4);
            assert_eq!(host.bodies.body_logs.len(), 2);
        }
        drop(host);
        let messages: Vec<_> = logger.recent_entries(0, None, 128).0.into_iter()
            .filter(|entry| entry.target == "fitting_clothes")
            .map(|entry| entry.msg)
            .collect();
        assert_eq!(messages, [
            "Player: one", "Player: two", "Player: three", "Player: four",
            "Player: five", "Player: six",
        ]);
        let _ = std::fs::remove_file(dir.join("backlot.log"));
        let _ = std::fs::remove_dir(dir);
    }

    #[test]
    fn fitting_capture_failure_stays_visible_and_logs_without_check_outfits() {
        let (mut h, p, _) = fixture();
        let dir = std::env::temp_dir().join(format!("backlot-fit-log-{}", std::process::id()));
        let logger = std::sync::Arc::new(StructuredFileLogger::new(&dir, 16384).unwrap());
        h.set_logger(logger.clone());
        for i in [10, 1] {
            fitting_action(&mut h, i);
        }
        assert!(h.guarded_tick(2));
        assert!(!h.bodies.remove_on_apply);
        assert_eq!(h.bodies.clothing[0].label(), "unavailable");
        assert_eq!(h.bodies.clothing[1].label(), "No changes");
        assert!(h.guarded_tick(3));
        assert_eq!(h.bodies.clothing[0].label(), "unavailable");
        assert!(h.bridge.capture_exact_outfit(p).is_none());
        h.sync_builtin_system_tabs();
        h.menu_host.set_open(true);
        h.ui_ctrl.drawer.selected_tab = h
            .menu_host
            .tabs()
            .iter()
            .position(|t| t.title == "Bodies")
            .unwrap();
        let list = h.build_overlay_draw_list(1, None, 1920, 1080);
        assert!(list.commands.iter().any(|command| matches!(command,
            backlot_native::OverlayCommand::Text { text, .. }
                if text.contains("Remove player clothing: [RUN | unavailable]")
        )));
        h.bridge.set_exact_outfit(p, Some(mock_outfit(1)), 0);
        fitting_action(&mut h, 13);
        drop(h); // Joining the worker also waits for its last in-flight write.
        let entries = logger.recent_entries(0, None, 128).0;
        for expected in [
            "Next Apply: ON",
            "Player: unavailable",
            "Player: Clothing removed",
        ] {
            assert!(entries
                .iter()
                .any(|e| e.target == "fitting_clothes" && e.msg == expected),
                "missing {expected:?} after worker join: {entries:?}");
        }
        for prefix in ["Player: Apply", "Player: Worker confirmed"] {
            assert_eq!(entries.iter().filter(|entry| {
                entry.target == "body_fit" && entry.msg.starts_with(prefix)
                    && entry.msg.contains("Broad") && entry.msg.contains(&format!("actor=#{}:{}", p.raw, p.gen))
            }).count(), 1, "expected one {prefix:?} after worker join: {entries:?}");
        }
        let _ = std::fs::remove_file(dir.join("backlot.log"));
        let _ = std::fs::remove_dir(dir);
    }

    #[test]
    fn fitting_waits_through_recovery_for_original_actors_confirmation() {
        let (mut h, p, _) = fixture();
        h.bridge.set_exact_outfit(p, Some(mock_outfit(1)), 0);
        for i in [10, 1] {
            fitting_action(&mut h, i);
        }
        assert!(h.dispatch_fit(p, None));
        assert!(h.guarded_tick(2));
        assert_eq!(h.bodies.fits[0].unwrap().state, FitState::RecoverySent(2));
        assert_eq!(h.bodies.clothing[0].label(), "Waiting for fit");
        assert_eq!(h.bridge.capture_exact_outfit(p), Some(mock_outfit(1)));
        assert!(h.guarded_tick(3));
        assert_eq!(h.bodies.clothing[0].label(), "1 removed");
    }

    #[test]
    fn fitting_restore_caps_retries_and_retains_manual_recovery() {
        let (mut h, p, _) = fixture();
        h.bridge.set_exact_outfit(p, Some(mock_outfit(1)), 3);
        fitting_action(&mut h, 10);
        fitting_action(&mut h, 1);
        assert!(h.guarded_tick(2));
        fitting_action(&mut h, 11);
        for tick in 3..=9 {
            h.reconcile_bodies();
            assert!(h.guarded_tick(tick));
        }
        assert_eq!(h.bridge.capture_exact_outfit(p).unwrap().1.count, 1);
        fitting_action(&mut h, 11);
        assert_eq!(h.bridge.capture_exact_outfit(p), Some(mock_outfit(1)));
        assert!(h.bodies.fits[0].is_some());
    }

    #[test]
    fn fitting_one_shot_is_actor_local_and_dress_keeps_fit() {
        let (mut h, p, n) = fixture();
        h.bridge.set_exact_outfit(p, Some(mock_outfit(1)), 0);
        h.bridge.set_exact_outfit(n, Some(mock_outfit(2)), 0);
        for i in [3, 10, 1, 4] {
            fitting_action(&mut h, i);
        }
        assert_eq!(h.bridge.capture_exact_outfit(p), Some(mock_outfit(1)));
        assert!(h.guarded_tick(2));
        assert_eq!(h.bridge.capture_exact_outfit(p).unwrap().1.count, 1);
        assert_eq!(h.bridge.capture_exact_outfit(n), Some(mock_outfit(2)));
        for i in [0, 1, 10, 4] {
            fitting_action(&mut h, i);
        }
        assert!(h.guarded_tick(3));
        assert_eq!(h.bridge.capture_exact_outfit(n).unwrap().1.count, 1);
        fitting_action(&mut h, 11);
        assert_eq!(h.bridge.capture_exact_outfit(p), Some(mock_outfit(1)));
        assert_eq!(h.bodies.fits[0].unwrap().choice, 1);
        assert_eq!(h.bridge.capture_exact_outfit(n).unwrap().1.count, 1);
        fitting_action(&mut h, 3);
        assert_eq!(h.bridge.capture_exact_outfit(n), Some(mock_outfit(2)));
    }

    #[test]
    fn fitting_cancels_on_timeout_recall_or_incomplete_snapshot() {
        for case in 0..5 {
            let (mut h, p, _) = fixture();
            let mut original = mock_outfit(1);
            if case == 3 {
                original.1.model += 1;
            }
            if case == 2 {
                original.1.components[0].wearable_state_hash = 0;
            }
            h.bridge.set_exact_outfit(p, Some(original.clone()), 0);
            fitting_action(&mut h, 10);
            fitting_action(&mut h, 1);
            if case == 1 {
                fitting_action(&mut h, 8);
            } else if case == 4 {
                fitting_action(&mut h, 1);
            }
            assert!(h.guarded_tick(if case == 0 { 121 } else { 2 }));
            assert!(h.guarded_tick(122));
            assert_eq!(h.bridge.capture_exact_outfit(p), Some(original));
        }
    }

    #[test]
    fn fitting_blocks_ordinary_preview_until_dressed_and_skips_during_play() {
        let (mut h, p, _) = preview_fixture();
        h.bridge.set_exact_outfit(p, Some(mock_outfit(1)), 1);
        fitting_action(&mut h, 10);
        fitting_action(&mut h, 1);
        assert!(h.guarded_tick(3));
        assert_eq!(h.bridge.capture_exact_outfit(p).unwrap().1.count, 1);
        preview_action(&mut h, "play");
        assert!(h.preview_instance().is_none());
        assert!(h.guarded_tick(4));
        preview_action(&mut h, "play");
        assert!(h.preview_instance().is_some());
        assert_eq!(h.bridge.capture_exact_outfit(p), Some(mock_outfit(1)));
        fitting_action(&mut h, 10);
        fitting_action(&mut h, 1);
        assert!(h.guarded_tick(5));
        assert_eq!(h.bridge.capture_exact_outfit(p), Some(mock_outfit(1)));
    }

    #[test]
    fn fitting_teardown_bounds_attempts_and_preserves_failed_snapshot() {
        let (mut h, p, n) = fixture();
        h.bridge.set_exact_outfit(p, Some(mock_outfit(1)), 4);
        h.bridge.set_exact_outfit(n, Some(mock_outfit(2)), 1);
        for i in [3, 10, 1, 10, 4] {
            fitting_action(&mut h, i);
        }
        assert!(h.guarded_tick(2));
        assert!(h.dress_fit(0).is_err());
        h.restore_native_state(2);
        assert!(h.body_restore_pending());
        assert_eq!(h.bridge.capture_exact_outfit(p).unwrap().1.count, 1);
        assert_eq!(h.bridge.capture_exact_outfit(n), Some(mock_outfit(2)));
        h.restore_native_state(2);
        assert!(!h.body_restore_pending());
        assert_eq!(h.bridge.capture_exact_outfit(p), Some(mock_outfit(1)));
    }

    #[test]
    fn fitting_save_dresses_trip_forgets_and_replacement_is_untouched() {
        for case in 0..3 {
            let (mut h, p, _) = fixture();
            h.bridge.set_exact_outfit(p, Some(mock_outfit(1)), u8::from(case == 0));
            fitting_action(&mut h, 10);
            fitting_action(&mut h, 1);
            assert!(h.guarded_tick(2));
            let changed = h.bridge.capture_exact_outfit(p);
            assert_eq!(changed.as_ref().unwrap().1.count, 1);
            match case {
                0 => {
                    h.prepare_for_save_or_load(3);
                    assert!(!h.body_restore_pending());
                    assert_eq!(h.bridge.capture_exact_outfit(p), Some(mock_outfit(1)));
                }
                1 => {
                    h.halt_without_native_output(3);
                    assert_eq!(h.bridge.capture_exact_outfit(p), changed);
                }
                _ => {
                    h.bridge.set_actor_native_binding(p, 999, 1);
                    fitting_action(&mut h, 11);
                    assert_eq!(h.bridge.capture_exact_outfit(p), changed);
                }
            }
        }
    }

    #[test]
    fn admission_preserves_scoped_clip_provenance_and_rejects_ambiguous_stems() {
        use backlot_stage::admission::Admission;
        let (mut host, actor, _) = configured_preview(false, true, false);
        let snapshot = host.manifests.current();
        let strict = Admission::strict();
        let library = &mut host.bclip_library;
        let (key, clip) = library.iter().next().map(|(k, c)| (k.to_owned(), c.clone())).unwrap();
        let (pack, _) = key.split_once(':').unwrap();
        library.insert_for_pack(pack, "clips/extra.bclip", clip.clone());
        assert!(strict.clip(&snapshot, library, "extra", actor).is_err());
        assert!(strict.clip(&snapshot, library, &format!(r".\{pack}:clips\extra.bclip"), actor).is_err());
        library.insert("clips/extra.bclip", clip);
        assert!(host.runner.admission.clip(&snapshot, library, "extra", actor).is_err());
        assert!(host.runner.admission.clip(&snapshot, library, &format!("{pack}:clips/extra.bclip"), actor).is_ok());
        assert!(strict.clip(&snapshot, library, "clips/extra.bclip", actor).is_ok());
    }

    #[test]
    fn admission_rechecks_preview_ipc_deferred_and_direct_before_mutation() {
        use backlot_stage::admission::Admission;
        let (mut host, a, b) = configured_preview(true, true, false);
        let snapshot = host.manifests.current();
        let (&id, name) = snapshot.scene_full_ids.iter().next().unwrap();
        let clip = host.bclip_library.keys().next().unwrap().to_owned();
        let handles = [a, b].map(|h| pack_opaque_handle(h.raw, h.gen));
        assert!(host.runner.admission.scene(&snapshot, id, [a, b]).is_ok());
        host.runner.admission = Admission::strict();
        let pending = host.pending_init_cmds.len();
        preview_action(&mut host, "play");
        assert!(host.preview_instance().is_none());
        assert!(matches!(
            host.apply_start_scene_ipc(name, &[a.raw, b.raw]),
            StudioIpcResponse::ActionAck { ok: false, .. }
        ));
        host.apply_deferred_actions_into(vec![
            DeferredPluginAction::TriggerScene { scene_hash: id, actor_handle: handles[0] },
            DeferredPluginAction::TriggerSceneMulti {
                scene_hash: id, actor_handles: handles.to_vec(), anchor_hash: 0,
            },
        ], 3, false);
        assert!(host.play_clip(a, &clip, DirectClipOptions::default()).is_err());
        assert_eq!(host.runner.active_count(), 0);
        assert_eq!(host.pending_init_cmds.len(), pending);
    }

    #[test]
    fn admission_positive_routes_and_live_invalidation() {
        use backlot_stage::admission::Admission;
        for route in ["preview", "ipc", "multi", "single", "direct"] {
            let (mut host, a, b) = configured_preview(false, true, false);
            let mut pack = backlot_stage::parse_manifest_toml(include_str!(
                "../../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care/manifest.toml"
            )).unwrap();
            pack.pack.content_rating = backlot_stage::ContentRating::Mature;
            if route == "single" {
                let scene = &mut pack.scenes[0];
                scene.roles.truncate(1);
                let node = &mut scene.nodes[0];
                node.clips.truncate(1);
                node.contacts.clear();
                node.keyframes.clear();
                node.postures.remove("target");
                host.swap_packs(&[pack], 2);
            }
            let snapshot = host.manifests.current();
            let (&id, name) = snapshot.scene_full_ids.iter().next().unwrap();
            let handles = [a, b].map(|h| pack_opaque_handle(h.raw, h.gen));
            match route {
                "preview" => {
                    preview_action(&mut host, "swap");
                    preview_action(&mut host, "play");
                    let scene = host.runner.active_scene(host.preview_instance().unwrap()).unwrap();
                    assert_eq!(scene.role_bindings["initiator"], b);
                    assert_eq!(scene.role_bindings["target"], a);
                }
                "ipc" => {
                    assert!(matches!(host.apply_start_scene_ipc(name, &[]),
                        StudioIpcResponse::ActionAck { ok: true, .. }));
                }
                "single" => {
                    let action = || DeferredPluginAction::TriggerScene { scene_hash: id, actor_handle: handles[0] };
                    let approved = std::mem::replace(&mut host.runner.admission, Admission::strict());
                    host.apply_deferred_actions_into(vec![action()], 2, false);
                    assert_eq!(host.runner.active_count(), 0);
                    host.runner.admission = approved;
                    host.apply_deferred_actions_into(vec![action()], 2, false);
                }
                "multi" => host.apply_deferred_actions_into(vec![DeferredPluginAction::TriggerSceneMulti {
                    scene_hash: id, actor_handles: handles.to_vec(), anchor_hash: 0,
                }], 2, false),
                "direct" => {
                    let clip = host.bclip_library.keys().next().unwrap().to_owned();
                    host.play_clip(a, &clip, DirectClipOptions::default()).unwrap();
                }
                _ => unreachable!(),
            }
            assert_eq!(host.runner.active_count() + host.direct_clips.active_count(), 1, "{route}");
            assert!(host.guarded_tick(3));
            assert_eq!(host.runner.active_count() + host.direct_clips.active_count(), 1, "{route}");
            if matches!(route, "direct" | "multi") {
                // Even an otherwise eligible replacement cannot inherit the old playback.
                host.bridge.set_actor_native_binding(a, 9999, 1);
            } else {
                host.runner.admission = Admission::strict();
            }
            assert!(host.guarded_tick(4));
            assert_eq!(host.runner.active_count() + host.direct_clips.active_count(), 0, "{route}");
        }
    }

    #[test]
    fn admission_fails_closed_without_current_unambiguous_adult_evidence() {
        use backlot_stage::admission::Admission;
        let (mut host, a, b) = configured_preview(true, true, true);
        host.bridge.set_exact_outfit(a, Some(mock_outfit(1)), 0);
        host.bridge.set_exact_outfit(b, Some(mock_outfit(2)), 0);
        let snapshot = host.manifests.current();
        let (&id, name) = snapshot.scene_full_ids.iter().next().unwrap();
        let clip = host.bclip_library.keys().next().unwrap().to_owned();
        for policy in [
            Admission::development(false, vec![0x1000], vec![]),
            Admission::development(true, vec![], vec![0x1000]),
            Admission::development(true, vec![0x1000, 0x2000], vec![0x1000]),
            Admission::strict(),
        ] {
            host.runner.admission = policy;
            assert!(host.guarded_tick(host.last_tick + 1));
            assert!(host.runner.admission.scene(&snapshot, id, [a, b]).is_err());
            preview_action(&mut host, "swap");
            preview_action(&mut host, "coats");
            preview_action(&mut host, "play");
            assert!(host.preview_instance().is_none());
            assert_eq!(host.leases.active_count(), 0);
            assert_eq!(host.bridge.capture_exact_outfit(a), Some(mock_outfit(1)));
            assert_eq!(host.bridge.capture_exact_outfit(b), Some(mock_outfit(2)));
            assert!(matches!(host.apply_start_scene_ipc(name, &[a.raw, b.raw]),
                StudioIpcResponse::ActionAck { ok: false, .. }));
            assert!(host.play_clip(a, &clip, DirectClipOptions::default()).is_err());
        }
        host.runner.admission = Admission::development(true, vec![0x1000], vec![]);
        assert!(host.guarded_tick(host.last_tick + 1));
        assert!(host.runner.admission.scene(&snapshot, id, [a, b]).is_ok());
        host.bridge.set_actor_native_binding(b, 9999, 1);
        preview_action(&mut host, "play");
        assert!(host.preview_instance().is_none());
        assert!(host.play_clip(b, &clip, DirectClipOptions::default()).is_err());
        assert_eq!(host.leases.active_count(), 0);
        host.runner.admission.reset_session();
        assert!(host.runner.admission.scene(&snapshot, id, [a]).is_err());
    }

    #[test]
    fn admission_reload_raises_rating_and_stops_scene_and_direct_clip() {
        let (mut host, a, b) = configured_preview(false, false, false);
        let snapshot = host.manifests.current();
        let name = snapshot.scene_full_ids.values().next().unwrap();
        let clip = host.bclip_library.keys().next().unwrap().to_owned();
        assert!(matches!(host.apply_start_scene_ipc(name, &[a.raw, b.raw]),
            StudioIpcResponse::ActionAck { ok: true, .. }));
        let other = host.main_snapshot.actors.iter().find(|s| s.handle != a && s.handle != b).unwrap().handle;
        host.play_clip(other, &clip, DirectClipOptions::default()).unwrap();
        let mut pack = backlot_stage::parse_manifest_toml(include_str!(
            "../../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care/manifest.toml"
        )).unwrap();
        pack.pack.content_rating = backlot_stage::ContentRating::Mature;
        host.swap_packs(&[pack], 2);
        assert!(host.guarded_tick(3));
        assert_eq!(host.runner.active_count(), 0);
        assert_eq!(host.direct_clips.active_count(), 0);
    }

    fn preview_action(host: &mut RuntimeHost<MockBridge>, name: &str) {
        let key = hash_canonical_str(&format!("backlot.sys.preview.{name}"));
        host.handle_builtin_system_action(key);
    }

    #[test]
    fn test_actor_binds_only_after_snapshot_and_keeps_bystanders_intact() {
        for spawn in [15, 16] {
            let (mut h, player, near) = fixture();
            h.bridge.set_exact_outfit(near, Some(mock_outfit(2)), 0);
            for action in [1, 3, spawn] {
                fitting_action(&mut h, action);
            }
            assert!(h.has_test_actor());
            assert!(h.bodies.npc.is_none());
            assert!(h.spawn_test_actor(true).is_err());
            assert!(h.next_fit_npc().is_err());
            assert!(h.guarded_tick(2));
            let actor = h.bodies.npc.expect("selected after capture").handle;
            assert_ne!(actor, player);
            assert_ne!(actor, near);
            assert!(h.test_actor_label().contains("Selected"));
            let outfit = h.bridge.capture_exact_outfit(actor).unwrap();
            h.bridge.set_exact_outfit(actor, Some(outfit), 1);
            fitting_action(&mut h, 4);
            assert!(h.guarded_tick(3));
            fitting_action(&mut h, 14);
            assert_eq!(h.bridge.capture_exact_outfit(actor).unwrap().1.count, 1);
            fitting_action(&mut h, 17);
            assert!(h.body_restore_pending());
            assert!(h.has_test_actor());
            assert!(h.bridge.actor_root(actor).is_some());
            assert!(h.guarded_tick(4));
            fitting_action(&mut h, 17);
            assert!(!h.has_test_actor());
            assert!(h.bridge.actor_root(actor).is_none());
            assert_eq!(h.bridge.capture_exact_outfit(near), Some(mock_outfit(2)));
            assert!(h.bodies.fits[1].is_none());
            assert_eq!(h.bodies.fits[0].unwrap().target.handle, player);
        }
    }

    #[test]
    fn test_actor_requires_explicit_pair_and_teardown_releases_scene_before_delete() {
        let (mut h, _, near) = preview_fixture_with_origin(false);
        fitting_action(&mut h, 15);
        assert!(!h.has_test_actor(), "must not replace another actor's fit");
        fitting_action(&mut h, 5);
        fitting_action(&mut h, 15);
        assert!(h.guarded_tick(3));
        let spawned = h.bodies.npc.unwrap().handle;
        preview_action(&mut h, "play");
        assert!(h.preview_instance().is_none());
        fitting_action(&mut h, 6);
        preview_action(&mut h, "swap");
        preview_action(&mut h, "play");
        assert!(h.preview_instance().is_some());
        assert!(h.runner.is_actor_in_scene(spawned));
        assert!(!h.runner.is_actor_in_scene(near));
        assert!(h.remove_test_actor().is_err());
        assert_eq!(h.prepare_for_save_or_load(4), 1);
        assert!(!h.body_restore_pending());
        assert!(h.bridge.actor_root(spawned).is_none());
        assert!(h.bridge.actor_root(near).is_some());
    }

    #[test]
    fn test_actor_cancel_before_snapshot_disabled_load_and_gate_trip() {
        let (mut h, player, _) = fixture();
        let lease = h
            .leases
            .acquire(
                player,
                17,
                LeaseScope::Appearance,
                1,
                None,
                EmergencyReleaseMask::default(),
                &mut h.pending_init_cmds,
            )
            .unwrap();
        assert!(h.spawn_test_actor(true).is_err());
        assert!(h.leases.release(lease, &mut h.pending_init_cmds));
        fitting_action(&mut h, 16);
        assert!(h.has_test_actor());
        fitting_action(&mut h, 17);
        assert!(!h.body_restore_pending());
        assert!(h.guarded_tick(2));
        assert!(h.bodies.npc.is_none());
        h.load_bodies(Path::new("."), true);
        assert!(h.spawn_test_actor(false).is_err());

        let (mut h, _, _) = fixture();
        fitting_action(&mut h, 15);
        assert!(h.guarded_tick(2));
        let spawned = h.bodies.npc.unwrap().handle;
        h.halt_without_native_output(3);
        assert!(!h.has_test_actor());
        assert!(h.bridge.actor_root(spawned).is_some());
        assert!(h.spawn_test_actor(true).is_err());
    }

    #[test]
    fn test_actor_lost_binding_never_picks_a_nearby_replacement() {
        let (mut h, _, near) = fixture();
        fitting_action(&mut h, 15);
        assert!(h.guarded_tick(2));
        let spawned = h.bodies.npc.unwrap().handle;
        assert!(h.bridge.despawn_actor(spawned));
        assert!(h.guarded_tick(3));
        assert!(h.bodies.npc.is_none());
        assert!(h.test_actor_label().contains("Lost actor"));
        assert!(h.next_fit_npc().is_err());
        assert!(h.bridge.actor_root(near).is_some());
        fitting_action(&mut h, 17);
        assert!(!h.has_test_actor());
    }

    #[test]
    fn temporary_coats_require_both_classifications_opt_in_and_exact_pair() {
        for (adult, configured, actions, incomplete) in [
            (false, true, &["coats", "play"][..], false),
            (true, false, &["coats", "play"], false),
            (true, true, &["play"], false),
            (true, true, &["coats", "cancel", "play"], false),
            (true, true, &["coats", "swap", "play"], false),
            (true, true, &["coats", "scene", "play"], false),
            (true, true, &["coats", "play"], true),
        ] {
            let (mut h, a, b) = configured_preview(true, adult, configured);
            h.bridge.set_exact_outfit(a, Some(mock_outfit(1)), 3);
            let mut second = mock_outfit(2);
            if incomplete {
                second.1.components[1].wearable_state_hash = 0;
            }
            h.bridge.set_exact_outfit(b, Some(second.clone()), 0);
            for action in actions {
                preview_action(&mut h, action);
            }
            assert!(h.preview_instance().is_some());
            assert_eq!(h.bridge.capture_exact_outfit(a), Some(mock_outfit(1)));
            assert_eq!(h.bridge.capture_exact_outfit(b), Some(second));
        }
    }

    #[test]
    fn temporary_coats_fresh_request_after_idle_cancel_is_honored() {
        let (mut h, a, b) = configured_preview(true, true, true);
        h.bridge.set_exact_outfit(a, Some(mock_outfit(1)), 0);
        h.bridge.set_exact_outfit(b, Some(mock_outfit(2)), 0);
        for action in ["coats", "cancel", "coats", "play"] {
            preview_action(&mut h, action);
        }
        assert!(h.preview_instance().is_some());
        for actor in [a, b] {
            assert_eq!(h.bridge.capture_exact_outfit(actor).unwrap().1.count, 1);
        }
    }

    #[test]
    fn temporary_coats_missing_second_coat_or_snapshot_never_touches_first() {
        let mut without_coat = mock_outfit(2);
        without_coat.1.components[0].category_hash = 3;
        for second in [None, Some(without_coat)] {
            let (mut h, a, b) = configured_preview(true, true, true);
            // An accidental first write cannot be hidden by a successful rollback.
            h.bridge.set_exact_outfit(a, Some(mock_outfit(1)), 3);
            h.bridge.set_exact_outfit(b, second, 0);
            preview_action(&mut h, "coats");
            preview_action(&mut h, "play");
            assert!(h.preview_instance().is_some());
            assert_eq!(h.bridge.capture_exact_outfit(a), Some(mock_outfit(1)));
        }
    }

    #[test]
    fn temporary_coats_restore_on_cancel_and_completion_with_independent_fits() {
        for cancel in [true, false] {
            let (mut h, a, b) = configured_preview(true, true, true);
            let selected = h.body_pair();
            h.bridge.set_exact_outfit(a, Some(mock_outfit(1)), 1);
            h.bridge.set_exact_outfit(b, Some(mock_outfit(2)), 0);
            preview_action(&mut h, "swap");
            preview_action(&mut h, "coats");
            h.sync_builtin_system_tabs();
            preview_action(&mut h, "play");
            let active = h.runner.active_scene(h.preview_instance().unwrap()).unwrap();
            assert_eq!(active.role_bindings["initiator"], b);
            for actor in [a, b] {
                let current = h.bridge.capture_exact_outfit(actor).unwrap().1;
                assert_eq!(current.count, 1);
                assert_eq!(current.components[0].category_hash, 2);
            }
            if cancel {
                preview_action(&mut h, "cancel");
                h.reconcile_preview();
                assert_eq!(h.leases.active_count(), 2);
                assert_eq!(h.bridge.capture_exact_outfit(a).unwrap().1.count, 1);
                assert_eq!(h.bridge.capture_exact_outfit(b), Some(mock_outfit(2)));
            }
            for tick in 3..600 {
                assert!(h.guarded_tick(tick));
                if h.leases.active_count() == 0 {
                    break;
                }
            }
            assert!(h.preview_instance().is_none());
            assert_eq!(h.leases.active_count(), 0);
            assert_eq!(h.body_pair(), selected);
            for (actor, owner, scale) in [(a, 1, 1.05), (b, 2, 0.97)] {
                assert_eq!(h.bridge.capture_exact_outfit(actor), Some(mock_outfit(owner)));
                let layers = h.bridge.actor_pose_override_layers(actor).unwrap();
                assert_eq!(layers[&BODY_PROPORTION_MASK].2[0].local_scale, Some([scale; 3]));
            }
        }
    }

    #[test]
    fn temporary_coats_failed_play_consumes_consent_and_trip_forgets_without_writes() {
        let (mut h, a, b) = configured_preview(true, true, true);
        h.bridge.set_exact_outfit(a, Some(mock_outfit(1)), 0);
        h.bridge.set_exact_outfit(b, Some(mock_outfit(2)), 0);
        let start = h.main_snapshot.actors.iter().find(|s| s.handle == b).unwrap().bone_slice.0 as usize;
        let before = h.main_snapshot.bones[start];
        h.main_snapshot.bones[start].1.rotation = [0.0; 4];
        preview_action(&mut h, "coats");
        preview_action(&mut h, "play");
        assert!(h.preview_instance().is_none());
        assert_eq!(h.bridge.capture_exact_outfit(a), Some(mock_outfit(1)));
        h.main_snapshot.bones[start] = before;
        preview_action(&mut h, "play");
        assert!(h.preview_instance().is_some());
        assert_eq!(h.bridge.capture_exact_outfit(b), Some(mock_outfit(2)));
        preview_action(&mut h, "cancel");
        preview_action(&mut h, "coats");
        preview_action(&mut h, "play");
        assert!(h.preview_instance().is_some());
        h.halt_without_native_output(3);
        for actor in [a, b] {
            assert_eq!(h.bridge.capture_exact_outfit(actor).unwrap().1.count, 1);
        }
    }

    #[test]
    fn temporary_coats_reused_address_and_handle_with_new_seed_is_retired() {
        let (mut h, a, b) = configured_preview(true, true, true);
        h.bridge.set_exact_outfit(a, Some(mock_outfit(1)), 0);
        h.bridge.set_exact_outfit(b, Some(mock_outfit(2)), 0);
        preview_action(&mut h, "coats");
        preview_action(&mut h, "play");
        let replacement = h.bridge.capture_exact_outfit(b).unwrap();
        assert_eq!(replacement.1.count, 1);
        h.main_snapshot.actors.iter_mut().find(|s| s.handle == b).unwrap().actor_seed += 1;
        h.validate_playing_pair();
        assert_eq!(h.bridge.capture_exact_outfit(b), Some(replacement));
        assert_eq!(h.bridge.capture_exact_outfit(a), Some(mock_outfit(1)));
        assert_eq!(h.leases.active_count(), 0);
    }

    #[test]
    fn temporary_coats_manual_retry_after_exhaustion_releases_leases_and_blocks_play() {
        let (mut h, a, b) = configured_preview(true, true, true);
        h.bridge.set_exact_outfit(a, Some(mock_outfit(1)), 3);
        h.bridge.set_exact_outfit(b, Some(mock_outfit(2)), 0);
        for action in ["coats", "play", "cancel"] {
            preview_action(&mut h, action);
        }
        let snapshot = h.manifests.current();
        let (&id, name) = snapshot.scene_full_ids.iter().next().unwrap();
        for tick in 3..=6 {
            assert!(h.playback_recovery_pending());
            assert!(h.play_clip(a, "idle|wait", DirectClipOptions::default()).is_err());
            assert!(matches!(h.apply_start_scene_ipc(name, &[a.raw, b.raw]),
                StudioIpcResponse::ActionAck { ok: false, .. }));
            h.apply_deferred_actions_into(vec![DeferredPluginAction::TriggerSceneMulti {
                scene_hash: id, actor_handles: [a, b].map(|v| pack_opaque_handle(v.raw, v.gen)).to_vec(),
                anchor_hash: 0,
            }], tick, false);
            assert_eq!(h.runner.active_count(), 0);
            assert!(h.guarded_tick(tick));
        }
        assert_eq!(h.leases.active_count(), 0);
        assert_eq!(h.bridge.capture_exact_outfit(a).unwrap().1.count, 1);
        preview_action(&mut h, "play");
        assert!(h.preview_instance().is_none());
        preview_action(&mut h, "cancel");
        assert_eq!(h.bridge.capture_exact_outfit(a), Some(mock_outfit(1)));
    }

    #[test]
    fn temporary_coats_actor_loss_never_restores_a_replacement() {
        let (mut h, a, b) = configured_preview(true, true, true);
        h.bridge.set_exact_outfit(a, Some(mock_outfit(1)), 0);
        h.bridge.set_exact_outfit(b, Some(mock_outfit(2)), 0);
        preview_action(&mut h, "coats");
        preview_action(&mut h, "play");
        assert_eq!(h.bridge.capture_exact_outfit(b).unwrap().1.count, 1);
        h.bridge.set_actor_native_binding(b, 997, 999);
        h.bridge.set_exact_outfit(b, Some(mock_outfit(3)), 0);
        for tick in 3..=5 {
            assert!(h.guarded_tick(tick));
            assert!(!h.stamped_scratch.iter().any(|s| matches!(s.command,
                SceneCommand::SetAmbientAiLock { actor, locked: false } if actor == b
            )));
            assert_eq!(h.bridge.capture_exact_outfit(b), Some(mock_outfit(3)));
            assert_eq!(h.bridge.capture_exact_outfit(a), Some(mock_outfit(1)));
        }
        assert_eq!(h.leases.active_count(), 0);
    }

    mod paired_reach {
        use super::*;
        use backlot_bridge::bones::*;
        use backlot_stage::bclip::{Bclip, BclipFlags, BclipHeader, BclipTrack, BCLIP_VERSION};

        fn fixture(missing: Option<u16>) -> (RuntimeHost<MockBridge>, [EntityHandle; 2]) {
            let template = include_str!("../../backlot-cli/src/scaffold/pair.toml");
            let hands = include_str!("../../../tools/dev/paired-reach/paired-hands.toml");
            let pack = backlot_stage::parse_manifest_toml(&format!(
                "{}\n{hands}", template.replace("$id", "test.reach")
            )).unwrap();
            let (mut host, a, b) = fixture_with_packs(std::slice::from_ref(&pack));
            for binding in &pack.scenes[0].nodes[0].clips {
                let path = binding.bclip_path.as_deref().unwrap();
                let first = binding.role == "initiator";
                let arm = if first {
                    [SKEL_R_CLAVICLE, SKEL_R_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND]
                } else {
                    [SKEL_L_CLAVICLE, SKEL_L_UPPER_ARM, SKEL_L_FOREARM, SKEL_L_HAND]
                };
                // Opposite headings, straight T-pose arms. Only the paired correction
                // can rotate the authored identity upper arms during the hold.
                let pelvis = if first { [0.0, 0.0, 1.0, 0.0] } else { TransformPod::IDENTITY.rotation };
                let origin = [0.0, if first { -0.45 } else { 0.45 }, 0.0];
                let tracks: Vec<_> = [SKEL_PELVIS, SKEL_SPINE0, SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3]
                    .into_iter().chain(arm).filter(|id| Some(*id) != missing)
                    .map(|bone_id| BclipTrack {
                        bone_id,
                        translations: (bone_id == SKEL_PELVIS).then(|| vec![origin; 121]),
                        rotations: Some(vec![if bone_id == SKEL_PELVIS { pelvis } else { TransformPod::IDENTITY.rotation }; 121]),
                    }).collect();
                let clip = Bclip {
                    header: BclipHeader {
                        version: BCLIP_VERSION, flags: BclipFlags::TPOSE_REFERENCE,
                        fps: 30, frame_count: 121, duration_ms: 4000,
                        bone_count: tracks.len() as u16, marker_count: 0, reserved: 0,
                        clip_id_hash: hash_canonical_str(path),
                    },
                    tracks, root_motion: None, markers: Vec::new(),
                };
                host.bclip_library_mut().insert_for_pack(&pack.pack.id, path, std::sync::Arc::new(clip));
            }
            for i in [1, 0, 3, 4, 6] {
                host.handle_builtin_system_action(hash_canonical_str(ACTIONS[i]));
            }
            assert!(host.guarded_tick(2));
            assert!(host.body_pair().is_some());
            (host, [a, b])
        }

        #[test]
        fn incomplete_arm_refuses_preview_before_ownership() {
            for missing in [SKEL_R_FOREARM, SKEL_L_HAND] {
                let (mut host, _) = fixture(Some(missing));
                let before = host.bridge.executed_command_total;
                host.handle_builtin_system_action(hash_canonical_str("backlot.sys.preview.play"));
                assert!(host.preview_instance().is_none());
                assert_eq!(host.leases.active_count(), 0);
                assert!(host.pending_init_cmds.is_empty());
                assert_eq!(host.bridge.executed_command_total, before);
            }
        }

        #[test]
        fn cancel_hold_cancel_release_and_finish_reacquire_the_same_cast() {
            let (mut host, pair) = fixture(None);
            let extra = host.main_snapshot.actors.iter().find(|a| !pair.contains(&a.handle)).unwrap().handle;
            let before = host.bridge.actor_root(extra);
            let mask = hash_canonical_str("shared_origin_full_body");
            let mut tick = 2;
            for cancel_at in [Some(2.0), Some(2.9), None] {
                host.handle_builtin_system_action(hash_canonical_str("backlot.sys.preview.play"));
                let id = host.preview_instance().expect("pair must be reacquirable");
                let mut held = false;
                let mut released = false;
                for _ in 0..540 {
                    tick += 1;
                    assert!(host.guarded_tick(tick));
                    assert_eq!(host.bridge.actor_root(extra), before);
                    assert!(host.bridge.actor_pose_override_layers(extra).unwrap().is_empty());
                    if host.preview_instance().is_none() {
                        break;
                    }
                    let elapsed = host.runner.node_elapsed_sec(id).unwrap();
                    if (1.8..3.1).contains(&elapsed) {
                        assert_eq!(host.bridge.ai_locked_count(), 2);
                        for (actor, upper) in pair.into_iter().zip([SKEL_R_UPPER_ARM, SKEL_L_UPPER_ARM]) {
                            let (_, weight, poses) = &host.bridge.actor_pose_override_layers(actor).unwrap()[&mask];
                            assert_eq!(*weight, 1.0);
                            let q = poses.iter().find(|p| p.bone_id == upper).unwrap().local_rotation.unwrap();
                            assert!(q[3].abs() < 0.999999, "unchanged arm at {elapsed}");
                        }
                        held |= elapsed < 2.4;
                        released |= elapsed >= 2.8;
                    }
                    if cancel_at.is_some_and(|at| elapsed >= at) {
                        host.handle_builtin_system_action(hash_canonical_str("backlot.sys.preview.cancel"));
                        break;
                    }
                }
                assert!(held);
                assert_eq!(released, cancel_at != Some(2.0));
                tick += 1;
                assert!(host.guarded_tick(tick));
                assert!(host.preview_instance().is_none());
                assert_eq!(host.runner.active_count(), 0);
                assert_eq!(host.leases.active_count(), 0);
                assert_eq!(host.bridge.ai_locked_count(), 0);
                for actor in pair {
                    assert!(!host.bridge.is_kinematic_shell_active(actor));
                    assert!(!host.bridge.actor_pose_override_layers(actor).unwrap().contains_key(&mask));
                }
            }
        }
    }

    #[test]
    fn shared_origin_requires_selected_pair_and_live_pose_through_release() {
        let (mut host, player, npc) = preview_fixture_with_origin(true);
        let play = hash_canonical_str("backlot.sys.preview.play");
        host.handle_builtin_system_action(hash_canonical_str("backlot.sys.preview.target"));
        host.handle_builtin_system_action(play);
        assert!(host.preview_instance().is_none());
        host.select_body_pair().unwrap();
        let start = host
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == npc)
            .unwrap()
            .bone_slice
            .0 as usize;
        let original = host.main_snapshot.bones[start];
        for invalid in [f32::NAN, 0.0] {
            host.main_snapshot.bones[start].1.rotation = [invalid; 4];
            host.handle_builtin_system_action(play);
            assert!(host.preview_instance().is_none());
            assert_eq!(host.leases.active_count(), 0);
        }
        host.main_snapshot.bones[start] = original;
        let bystander = host.main_snapshot.actors.iter_mut()
            .find(|a| a.handle != player && a.handle != npc).unwrap();
        let before = bystander.root;
        bystander.root.position = [0.5, 0.0, 0.0];
        host.handle_builtin_system_action(play);
        assert!(host.preview_instance().is_none());
        assert_eq!(host.leases.active_count(), 0);
        host.main_snapshot.actors.iter_mut()
            .find(|a| a.handle != player && a.handle != npc).unwrap().root = before;
        host.handle_builtin_system_action(hash_canonical_str("backlot.sys.preview.swap"));
        host.handle_builtin_system_action(play);
        assert!(host.preview_instance().is_some());
        assert!(host.bridge.set_actor_flags(npc, ActorStateFlags::empty()));
        assert!(host.guarded_tick(3));
        assert!(host.preview_instance().is_none());
        assert_eq!(host.leases.active_count(), 0);
        assert_eq!(host.bridge.ai_locked_count(), 0);
        for actor in [player, npc] {
            assert!(host
                .bridge
                .actor_pose_override_layers(actor)
                .unwrap()
                .contains_key(&BODY_PROPORTION_MASK));
        }
    }

    #[test]
    fn selected_pair_survives_swap_play_cancel_and_natural_end() {
        use backlot_stage::manifest::{KeyframeKind, KeyframeSpec};
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
        let mut pack = backlot_stage::parse_manifest_toml(
            &std::fs::read_to_string(base.join("manifest.toml")).unwrap(),
        ).unwrap();
        pack.pack.content_rating = backlot_stage::manifest::ContentRating::Mature;
        pack.pack.tags.push("adult".into());
        pack.scenes[0].content_rating = backlot_stage::manifest::ContentRating::Mature;
        pack.scenes[0].tags.push("adult".into());
        let node = &mut pack.scenes[0].nodes[0];
        node.looping = false;
        for time_sec in [0.0, node.duration_sec - 0.1] {
            for kind in [KeyframeKind::GarmentState, KeyframeKind::VariationSwap] {
                node.keyframes.push(KeyframeSpec {
                    time_sec,
                    kind,
                    role: "initiator".into(),
                    params: BTreeMap::new(),
                    garment_slot: Some(GarmentSlot::Outerwear),
                    garment_state: Some(GarmentState::Removed),
                });
            }
        }
        let (mut host, player, npc) = selected_preview(&base, &pack);
        assert!(host.ui_ctrl.drawer.search_query.is_empty());
        let check = |h: &RuntimeHost<MockBridge>| {
            assert!(!h.stamped_scratch.iter().any(|s| matches!(s.command,
                SceneCommand::SnapshotActorAppearance { .. }
                    | SceneCommand::RestoreActorAppearance { .. }
                    | SceneCommand::SetGarmentState { .. }
                    | SceneCommand::SwapVariation { .. }
                    | SceneCommand::ApplyGarmentAction { .. }
            )));
            for (handle, scale) in [(player, 1.05), (npc, 0.97)] {
                let layers = h.bridge.actor_pose_override_layers(handle).unwrap();
                assert_eq!(
                    layers[&BODY_PROPORTION_MASK].2[0].local_scale,
                    Some([scale; 3])
                );
            }
        };
        for action in ["swap", "play"] {
            host.menu_host
                .activate_item(hash_canonical_str(&format!("backlot.sys.preview.{action}")))
                .unwrap();
        }
        assert!(host.guarded_tick(3));
        let scene = host
            .runner
            .active_scene(host.preview_instance().unwrap())
            .unwrap();
        check(&host);
        assert!(!scene.permits_outerwear([npc, player]));
        assert_eq!(scene.role_bindings["initiator"], npc);
        assert_eq!(scene.role_bindings["target"], player);
        for t in 4..90 {
            assert!(host.guarded_tick(t));
            check(&host);
        }
        assert!(host.preview_instance().is_some());
        host.menu_host
            .activate_item(hash_canonical_str("backlot.sys.preview.cancel"))
            .unwrap();
        assert!(host.guarded_tick(90));
        assert!(host.preview_instance().is_none());
        check(&host);
        host.menu_host
            .activate_item(hash_canonical_str("backlot.sys.preview.play"))
            .unwrap();
        assert!(host.guarded_tick(91));
        check(&host);
        assert!(host.preview_instance().is_some());
        for t in 92..600 {
            assert!(host.guarded_tick(t));
            check(&host);
            if host.preview_instance().is_none() {
                break;
            }
        }
        assert!(host.preview_instance().is_none());
        assert_eq!(host.leases.active_count(), 0);
        assert_eq!(host.bodies.npc.unwrap().handle, npc);
    }

    #[test]
    fn recycled_npc_cannot_be_silently_replaced_in_preview() {
        let (mut host, _, npc) = preview_fixture();
        host.bridge.set_actor_native_binding(npc, 999, 1);
        assert!(host.guarded_tick(3));
        host.sync_builtin_system_tabs();
        host.handle_builtin_system_action(hash_canonical_str(ACTIONS[6]));
        for name in ["scene", "play"] {
            host.handle_builtin_system_action(hash_canonical_str(&format!(
                "backlot.sys.preview.{name}"
            )));
        }
        assert!(host.preview_instance().is_none());
        assert!(host.bodies.npc.is_none());
    }

    #[test]
    fn retired_npc_does_not_block_selecting_another() {
        let (mut host, _, npc) = fixture();
        host.next_fit_npc().unwrap();
        host.apply_fit(1).unwrap();
        assert!(host.guarded_tick(2));
        assert!(host.bridge.despawn_actor(npc));
        assert!(host.guarded_tick(3));
        assert!(host.bodies.fits[1].is_none());
        host.next_fit_npc().unwrap();
        host.apply_fit(1).unwrap();
        let other = host.bodies.npc.unwrap().handle;
        assert_ne!(other, npc);
        assert!(host.bridge.last_pose_overrides(other).is_some());
    }

    #[test]
    fn lost_before_first_snapshot_waits_for_rig_then_recovers_only_once() {
        let (mut host, _, npc) = fixture();
        host.next_fit_npc().unwrap();
        host.apply_fit(1).unwrap();
        host.bridge.set_actor_native_binding(npc, 0, 0);
        assert!(host.dispatch_fit(npc, None));
        assert!(host.guarded_tick(2));
        assert_eq!(host.bodies.fits[1].unwrap().state, FitState::Waiting);
        host.bridge.set_actor_native_binding(npc, 103, 55);
        assert!(host.guarded_tick(3));
        assert_eq!(
            host.bodies.fits[1].unwrap().state,
            FitState::RecoverySent(3)
        );
        assert!(host.dispatch_fit(npc, None));
        for tick in 4..10 {
            assert!(host.guarded_tick(tick));
            assert_eq!(host.bodies.fits[1].unwrap().state, FitState::RecoveryFailed);
        }
        assert_eq!(host.bridge.pose_override_apply_count(), 2);
    }

    #[test]
    fn omitted_preview_member_is_released_by_owner_even_without_snapshot() {
        let (mut host, _, npc) = preview_fixture();
        host.handle_builtin_system_action(hash_canonical_str("backlot.sys.preview.play"));
        for tick in 3..90 {
            assert!(host.guarded_tick(tick));
        }
        assert!(host.bridge.is_kinematic_shell_active(npc));
        host.main_snapshot.actors.retain(|a| a.handle != npc);
        host.reconcile_bodies();
        assert!(host.preview_instance().is_none());
        assert!(host.bodies.fits[1].is_none());
        assert!(host.guarded_tick(90));
        assert!(!host.bridge.is_kinematic_shell_active(npc));
        assert_eq!(host.bridge.ai_locked_count(), 0);
        assert!(host.bridge.actor_pose_override_layers(npc)
            .is_none_or(|layers| !layers.contains_key(&BODY_PROPORTION_MASK)));
    }

    // An independent restore can be pending when the preview loses its owner.
    // Exercise the real snapshot ledger without making F4 own an outfit.
    fn preview_with_queued_restore() -> (RuntimeHost<MockBridge>, EntityHandle) {
        let (mut host, _, npc) = preview_fixture();
        host.handle_builtin_system_action(hash_canonical_str("backlot.sys.preview.play"));
        for tick in 3..89 {
            assert!(host.guarded_tick(tick));
        }
        assert_eq!(host.bridge.unclosed_appearance_snapshots(), 0);
        let scene = SceneInstanceId::MAX;
        host.pending_init_cmds.push(SceneCommand::SnapshotActorAppearance { actor: npc, scene });
        assert!(host.guarded_tick(89));
        assert_eq!(host.bridge.unclosed_appearance_snapshots(), 1);
        host.pending_init_cmds.push(SceneCommand::RestoreActorAppearance { actor: npc, scene });
        (host, npc)
    }

    #[test]
    fn uncertain_preview_cleanup_waits_for_original_owner() {
        for owner in [103, 999] {
            let (mut host, npc) = preview_with_queued_restore();
            assert!(host.bridge.is_kinematic_shell_active(npc));
            host.bridge.set_actor_native_binding(npc, 0, 0);
            assert!(host.guarded_tick(90));
            assert!(host.preview_instance().is_none());
            assert!(host.bridge.is_kinematic_shell_active(npc));
            assert!(host.bodies.fits[1].is_some());
            assert!(host.preview_release_pending());
            host.bridge.set_actor_native_binding(npc, owner, 2);
            assert!(host.guarded_tick(91));
            assert!(!host.preview_release_pending());
            assert_eq!(host.bridge.is_kinematic_shell_active(npc), owner != 103);
            assert_eq!(host.bridge.unclosed_appearance_snapshots(), 0);
            assert_eq!(host.bodies.fits[1].is_some(), owner == 103);
        }
    }

    #[test]
    fn missing_model_or_seed_defers_release_until_identity_recovers() {
        for missing_model in [true, false] {
            let (mut host, npc) = preview_with_queued_restore();
            let a = host.main_snapshot.actors.iter_mut().find(|a| a.handle == npc).unwrap();
            if missing_model {
                a.archetype_hash = 0;
            } else {
                a.actor_seed = 0;
            }
            host.pending_init_cmds.push(SceneCommand::SetActorRootTransform {
                actor: npc,
                position: [123.0; 3],
                rotation: TransformPod::IDENTITY.rotation,
                no_offset: true,
            });
            host.reconcile_bodies();
            assert!(host.preview_instance().is_none());
            assert_eq!(host.bodies.fits[1].unwrap().state, FitState::RestorePending);
            assert!(host.bridge.is_kinematic_shell_active(npc));
            assert!(host.bridge.unclosed_appearance_snapshots() > 0);
            assert!(!host.pending_init_cmds.iter().any(|cmd| matches!(cmd,
                SceneCommand::RestoreActorAppearance { actor, .. }
                | SceneCommand::SetKinematicSceneShell { actor, .. }
                | SceneCommand::SetAmbientAiLock { actor, .. } if *actor == npc)));
            assert!(host.guarded_tick(90));
            assert!(host.stamped_scratch.iter().any(|s| matches!(s.command,
                SceneCommand::RestoreActorAppearance { actor, scene: SceneInstanceId::MAX } if actor == npc
            )));
            assert!(!host.stamped_scratch.iter().any(|s| matches!(s.command,
                SceneCommand::SetActorRootTransform { actor, .. } if actor == npc
            )));
            assert!(!host.bridge.is_kinematic_shell_active(npc));
            assert_eq!(host.bridge.ai_locked_count(), 0);
            assert_eq!(host.bridge.unclosed_appearance_snapshots(), 0);
            assert!(host.bodies.fits[1].is_none());
        }
    }

    #[test]
    fn changed_seed_or_model_at_same_address_discards_cleanup_and_fit() {
        for deferred in [false, true] {
            let (mut host, npc) = preview_with_queued_restore();
            assert!(host.bridge.unclosed_appearance_snapshots() > 0);
            if deferred {
                host.bridge.set_actor_native_binding(npc, 0, 0);
                assert!(host.guarded_tick(90));
                assert!(host.bridge.unclosed_appearance_snapshots() > 0);
                host.bridge.set_actor_native_binding(npc, 103, 1);
            }
            let a = host.main_snapshot.actors.iter_mut().find(|a| a.handle == npc).unwrap();
            if deferred {
                a.archetype_hash ^= 1;
            } else {
                a.actor_seed += 1;
            }
            host.reconcile_bodies();
            assert!(host.preview_instance().is_none());
            assert!(host.bodies.fits[1].is_none());
            assert!(host.bridge.last_pose_overrides(npc).is_none());
            assert!(host.guarded_tick(91));
            assert_eq!(host.bridge.unclosed_appearance_snapshots(), 0);
            assert!(!host.stamped_scratch.iter().any(|s| matches!(s.command,
                SceneCommand::RestoreActorAppearance { actor, .. }
                | SceneCommand::SetKinematicSceneShell { actor, .. }
                | SceneCommand::ApplyBonePoseOverrides { actor, .. }
                | SceneCommand::SetAmbientAiLock { actor, .. } if actor == npc)));
        }
    }

    #[test]
    fn playback_stops_before_posing_or_restoring_a_replacement() {
        for replace_player in [false, true] {
            let (mut host, player, npc) = preview_fixture();
            let replaced = if replace_player { player } else { npc };
            let other = if replace_player { npc } else { player };
            for key in ["swap", "play"] {
                host.handle_builtin_system_action(hash_canonical_str(&format!(
                    "backlot.sys.preview.{key}"
                )));
            }
            for tick in 3..90 {
                assert!(host.guarded_tick(tick));
            }
            assert!(host.preview_instance().is_some());
            host.bridge.set_actor_native_binding(replaced, 900, 1);
            assert!(host.bridge.set_actor_outfit_hash(replaced, 98765));
            assert!(host.guarded_tick(90));
            assert!(host.preview_instance().is_none());
            assert_eq!(host.leases.active_count(), 0);
            let sent = |actor| {
                host.stamped_scratch.iter().any(|s| {
                    matches!(s.command,
                SceneCommand::RestoreActorAppearance {actor:a, ..}
                | SceneCommand::SetActorRootTransform {actor:a, ..}
                | SceneCommand::ApplyBonePoseOverrides {actor:a, ..}
                | SceneCommand::SetAmbientAiLock {actor:a, ..} if a == actor)
                })
            };
            assert!(!sent(replaced));
            assert_eq!(host.bridge.unclosed_appearance_snapshots(), 0);
            assert!(sent(other));
            assert!(host.guarded_tick(91));
            let actor = host
                .main_snapshot
                .actors
                .iter()
                .find(|a| a.handle == replaced)
                .unwrap();
            assert_eq!(actor.outfit_hash, 98765);
            host.handle_builtin_system_action(hash_canonical_str("backlot.sys.preview.play"));
            assert!(host.preview_instance().is_none());
        }
    }
    #[test]
    fn safe_start_skips_catalog_even_on_later_reload() {
        let root = std::env::temp_dir().join(format!("backlot-safe-fit-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let paths = BacklotPaths::resolve(&root, Some(root.join("data")));
        let dir = paths.user_dir.join("bodies/Old");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("body.bmesh"), catalog::tests::fixture().to_bytes()).unwrap();
        let (mut host, _, _) = fixture();
        host.load_from_paths_with_options(&paths, 0, &BTreeSet::new(), true).unwrap();
        host.load_bodies(&paths.user_dir, false);
        assert_eq!(host.bodies.presets.len(), 3);
        assert_eq!(catalog::load(&paths.user_dir).len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_explicit_player_recall_accepts_current_model_and_verified_identity() {
        let root = std::env::temp_dir().join(format!("backlot-fit-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let (mut host, _, _) = fixture();
        host.load_bodies(&root, false);
        let pkg = package::Package {
            identity: "a".repeat(64).into(),
            summary: "test".into(),
            ..Default::default()
        };
        host.bodies.presets[0].package = Some(pkg.clone());
        host.apply_fit(0).unwrap();
        assert!(host.guarded_tick(2));
        host.flush_cast_worker();
        host.save_player_fit().unwrap();
        for _ in 0..500 {
            host.bodies.favorite.poll();
            if host.bodies.favorite.status() != "Requested" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(host.bodies.favorite.label().contains("#aaaaaaaaaaaa"));
        let (mut next, player, _) = fixture();
        next.load_bodies(&root, false);
        assert_eq!(next.bodies.fits, [None, None]);
        assert!(next.recall_player_fit().is_err());
        next.bodies.presets[1].package = Some(package::Package {
            identity: "b".repeat(64).into(),
            summary: "changed".into(),
            ..Default::default()
        });
        assert!(next.recall_player_fit().is_err());
        next.bodies.presets[1].package = Some(pkg);
        let i = next
            .main_snapshot
            .actors
            .iter()
            .position(|a| a.handle == player)
            .unwrap();
        let model = next.main_snapshot.actors[i].archetype_hash;
        next.main_snapshot.actors[i].archetype_hash = model + 1;
        assert!(next.recall_player_fit().is_err());
        next.main_snapshot.actors[i].archetype_hash = model;
        next.main_snapshot.actors[i]
            .flags
            .remove(ActorStateFlags::IS_PLAYER);
        assert!(next.recall_player_fit().is_err());
        next.main_snapshot.actors[i]
            .flags
            .insert(ActorStateFlags::IS_PLAYER);
        next.recall_player_fit().unwrap();
        assert_eq!(next.bodies.fits[0].unwrap().choice, 1);
        assert!(next.bodies.fits[1].is_none());
        next.bodies.presets[0].error = Some("Broken".into());
        assert!(next.apply_fit(0).is_err());
        assert_eq!(next.bodies.fits[0].unwrap().choice, 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn inspection_host(pkg: package::Package) -> RuntimeHost<MockBridge> {
        let (mut host, _, _) = fixture();
        host.bodies.presets[0].package = Some(pkg);
        host.sync_builtin_system_tabs();
        host.menu_host.set_open(true);
        host.ui_ctrl.drawer.selected_tab = host
            .menu_host
            .tabs()
            .iter()
            .position(|t| t.title == "Bodies")
            .unwrap();
        host
    }

    #[test]
    fn inspection_follows_drawer_and_current_choice_without_applying() {
        use backlot_native::{dx12_overlay::InspectMesh, OverlayCommand};
        let mut host = inspection_host(package::Package {
            identity: "a".repeat(64).into(),
            arm: Some(Arc::new(InspectMesh {
                id: 17,
                parts: vec![],
            })),
            leg: Some(Arc::new(InspectMesh {
                id: 18,
                parts: vec![],
            })),
            ..Default::default()
        });
        let visible = |host: &RuntimeHost<MockBridge>, w| {
            host.build_overlay_draw_list(1, None, w, 720)
                .commands
                .into_iter()
                .find_map(|cmd| match cmd {
                    OverlayCommand::Inspect {
                        mesh,
                        rect: [x, y, width, height],
                        yaw,
                    } => {
                        assert!(x > 464. && x + width <= w as f32 && y + height <= 720.);
                        assert_eq!(width, height);
                        Some((mesh.id, yaw))
                    }
                    _ => None,
                })
        };
        let action = |h: &mut RuntimeHost<MockBridge>, i: usize| {
            assert!(h.handle_bodies_action(hash_canonical_str(ACTIONS[i])));
        };
        for label in ["Inspect mesh", "Rotate mesh"] {
            assert!(host
                .build_overlay_draw_list(1, None, 1280, 720)
                .commands
                .iter()
                .any(|cmd| matches!(cmd, OverlayCommand::Text {text,..} if text.contains(label))));
        }
        assert_eq!(visible(&host, 1280), None);
        action(&mut host, 18);
        assert_eq!(visible(&host, 1280), Some((17, 0.)));
        action(&mut host, 19);
        assert_eq!(visible(&host, 1280), Some((17, 30f32.to_radians())));
        assert_eq!(visible(&host, 640), None);
        let tab = host.ui_ctrl.drawer.selected_tab;
        host.ui_ctrl.drawer.selected_tab = usize::from(tab == 0);
        assert_eq!(visible(&host, 1280), None);
        host.ui_ctrl.drawer.selected_tab = tab;
        host.menu_host.set_open(false);
        assert_eq!(visible(&host, 1280), None);
        host.menu_host.set_open(true);
        action(&mut host, 18);
        assert_eq!(visible(&host, 1280).unwrap().0, 18);
        action(&mut host, 18);
        assert_eq!(visible(&host, 1280), None);
        action(&mut host, 18);
        action(&mut host, 0);
        assert_eq!(visible(&host, 1280), None);
        assert_eq!(host.bodies.fits, [None, None]);
        assert!(host.bodies.npc.is_none());
    }

    #[test]
    #[ignore = "requires BACKLOT_PRIVATE_SETS containing three converted packages"]
    fn private_sets_inspection_drawer() {
        let root = std::path::PathBuf::from(std::env::var_os("BACKLOT_PRIVATE_SETS").unwrap());
        let mut budget = 1 << 30;
        for name in ["UBE", "HIMBO0-TNG", "HIMBO1-TNG"] {
            let (_, pkg) = package::verify(&root.join(name), &mut budget).unwrap();
            let mut host = inspection_host(pkg);
            for _ in 0..2 {
                host.handle_bodies_action(hash_canonical_str(ACTIONS[18]));
                let list = host.build_overlay_draw_list(1, None, 1920, 1080);
                assert!(list.commands.iter().any(|cmd| matches!(cmd,
                    backlot_native::OverlayCommand::Inspect {mesh,..} if mesh.parts.iter().any(|p| !p.indices.is_empty() && !p.diffuse.is_empty())
                )), "{name}");
            }
        }
    }
}
