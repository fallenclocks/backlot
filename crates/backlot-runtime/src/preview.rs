//! Session-only cast and playback ownership. A menu row is never an actor index.
use super::*;
use backlot_bridge::bridge::ExactOutfit;
use backlot_stage::manifest::SceneSpec;
use backlot_stage::runner::outerwear::{Category, ExactOuterwear, Status, Transaction};

struct Wardrobe<'a, B>(&'a mut B, [Option<EntityHandle>; 2]);

impl<B: GameBridge> ExactOuterwear for Wardrobe<'_, B> {
    type Outfit = ExactOutfit;

    fn capture(&self, actor: EntityHandle) -> Option<(u64, ExactOutfit)> {
        if !self.1.contains(&Some(actor)) {
            return None;
        }
        let (owner, outfit) = self.0.capture_exact_outfit(actor)?;
        let entries = outfit.components.get(..outfit.count)?;
        if outfit.model == 0 || entries.is_empty() || entries.iter().any(|e| !e.is_captured()) {
            return None;
        }
        Some((owner, outfit))
    }

    fn ready(&self, actor: EntityHandle, owner: u64, category: Category) -> bool {
        category == Category::Coat && self.0.exact_coat_ready(actor, owner)
    }

    fn remove(&mut self, actor: EntityHandle, owner: u64, category: Category) -> bool {
        category == Category::Coat && self.0.remove_exact_coat(actor, owner)
    }

    fn restore(&mut self, actor: EntityHandle, owner: u64, outfit: &ExactOutfit) -> bool {
        self.1.contains(&Some(actor)) && self.0.restore_exact_outfit(actor, owner, outfit)
    }
}

const TONIC: &str = "backlot.poc.tonic-care:tonic_care_feed";
const TAB: &str = "backlot.sys.preview";
const ROLES: [&str; 2] = ["initiator", "target"];
const ACTIONS: [&str; 7] = [
    "backlot.sys.preview.scene",
    "backlot.sys.preview.initiator",
    "backlot.sys.preview.target",
    "backlot.sys.preview.play",
    "backlot.sys.preview.cancel",
    "backlot.sys.preview.swap",
    "backlot.sys.preview.coats",
];

// Include the native owner in automatic picks as well as explicit body selections.
type Member = bodies::Target;

#[derive(Debug)]
struct Playing {
    event: bodies::Event,
    id: SceneInstanceId,
    leases: [u64; 2],
    pinned: Option<[bodies::Target; 2]>,
    shared_origin: bool,
    coats: Option<Transaction<ExactOutfit>>,
    last_restore: Option<TickId>,
    original_clock: Option<(bool, f32)>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Pair {
    #[default]
    Automatic,
    Reselect,
    Selected([bodies::Target; 2]),
}

#[derive(Debug, Default)]
pub(super) struct Preview {
    scene: Option<(InternedId, u64)>,
    cast: [Option<Member>; 2],
    playing: Option<Playing>,
    // Explicit Bodies selection remains pinned across scene cycling and role swaps.
    body_pair: Pair,
    coats_requested: bool,
    recovery: Option<([bodies::Target; 2], Transaction<ExactOutfit>)>,
    cleanup: DeferredRelease,
}

#[derive(Debug)]
struct DeferredRelease {
    pair: Option<[bodies::Target; 2]>,
    commands: Vec<SceneCommand>,
}

impl Default for DeferredRelease {
    fn default() -> Self {
        Self { pair: None, commands: Vec::with_capacity(128) }
    }
}

// Support only contracts we can validate from a snapshot. Never bypass a
// restricted archetype or a required prop/seat by guessing at compatibility.
fn supported(scene: &SceneSpec) -> bool {
    scene.allowed_anchors.iter().any(|a| a == "open_ground")
        && scene.roles.len() == ROLES.len()
        && ROLES.iter().all(|slot| {
            scene.roles.iter().any(|r| {
                r.slot == *slot
                    && r.required
                    && r.archetype_tags.iter().any(|tag| tag == "any")
                    && r.skeleton_tags.iter().any(|tag| tag == "humanoid_biped")
            })
        })
}

fn range(scene: &SceneSpec) -> f32 {
    scene.trigger.as_ref().map_or(8.0, |t| t.max_distance_m)
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(super) fn preserves_appearance(&self, actor: EntityHandle) -> bool {
        self.native_mesh_bound(actor)
            || self.runner.preserves_appearance(actor)
            || self.preview.playing.as_ref().and_then(|p| p.pinned)
                .is_some_and(|pair| pair.iter().any(|t| t.handle == actor))
            || self.preview.cleanup.pair.is_some_and(|pair| pair.iter().any(|t| t.handle == actor))
    }

    pub(crate) fn preview_instance(&self) -> Option<SceneInstanceId> {
        let id = self.preview.playing.as_ref()?.id;
        self.runner.active_scene(id).map(|_| id)
    }

    fn member(&self, slot: usize) -> Option<&ActorSnapshot> {
        let selected = self.preview.cast[slot]?;
        self.main_snapshot
            .actors
            .iter()
            .find(|a| self.fit_target(a) == selected)
    }

    fn player_distance(&self, actor: &ActorSnapshot) -> Option<f32> {
        let player = self
            .main_snapshot
            .actors
            .iter()
            .find(|a| a.handle == self.main_snapshot.player_handle)?;
        let d = player
            .root
            .position_vec3()
            .distance(actor.root.position_vec3());
        d.is_finite().then_some(d)
    }

    fn available(&self, a: &ActorSnapshot, scene: &SceneSpec) -> bool {
        let blocked = ActorStateFlags::DEAD
            | ActorStateFlags::DOWNED
            | ActorStateFlags::IN_COMBAT
            | ActorStateFlags::IN_VEHICLE
            | ActorStateFlags::RAGDOLL
            | ActorStateFlags::LETHAL_PENDING
            | ActorStateFlags::ATTACHED_TO_PROP
            | ActorStateFlags::USING_SCENARIO;
        a.handle.is_valid()
            && a.handle.gen != 0
            && a.health_norm.is_finite()
            && a.health_norm > 0.0
            && !a.flags.intersects(blocked)
            && a.vehicle_handle.is_none()
            && a.active_anchor_id.is_none()
            && a.skeleton.pelvis_height_mm > 0
            && a.skeleton.arm_span_mm > 0
            && a.ground_normal[2] >= scene.approach.max_slope_deg.to_radians().cos()
            && self.player_distance(a).is_some_and(|d| d <= range(scene))
            && !self.runner.is_actor_in_scene(a.handle)
            && !self.direct_clips.is_playing_clip(a.handle, None)
            && !self
                .leases
                .leases_for(a.handle)
                .iter()
                .any(|l| l.scope.conflicts_with(LeaseScope::FullBodyScene))
    }

    fn cycle_role(&mut self, slot: usize, scene: &SceneSpec) {
        let other = self.preview.cast[1 - slot];
        let prev = self.preview.cast[slot];
        let next = self
            .main_snapshot
            .actors
            .iter()
            .filter(|a| {
                other.is_none_or(|m| m.handle.raw != a.handle.raw) && self.available(a, scene)
            })
            .min_by(|a, b| {
                if let Some(prev) = prev {
                    // Cycle by stable handle, wrapping once, independent of proximity changes.
                    let key = |h: EntityHandle| (h <= prev.handle, h);
                    key(a.handle).cmp(&key(b.handle))
                } else {
                    self.player_distance(a)
                        .partial_cmp(&self.player_distance(b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.handle.cmp(&b.handle))
                }
            })
            .map(|actor| self.fit_target(actor));
        self.preview.cast[slot] = next;
    }

    fn select_scene(&mut self, cycle: bool) {
        self.preview.coats_requested = false;
        let snap = self.manifests.current();
        let current = self.preview.scene.map(|s| s.0);
        let choice = snap
            .scenes
            .iter()
            .filter(|(_, s)| supported(s))
            .min_by_key(|(id, _)| {
                let h = **id;
                if cycle {
                    (current.is_some_and(|prev| h <= prev), h)
                } else {
                    (h != hash_canonical_str(TONIC), h)
                }
            });
        if let Some((&id, scene)) = choice {
            self.preview.scene = Some((id, snap.generation));
            if self.preview.body_pair == Pair::Automatic {
                self.preview.cast = [None; 2];
                self.cycle_role(0, scene);
                self.cycle_role(1, scene);
            }
        } else {
            self.preview.scene = None;
            self.preview.cast = [None; 2];
        }
    }

    pub(super) fn require_explicit_pair(&mut self) {
        self.preview.coats_requested = false;
        self.preview.body_pair = Pair::Reselect;
        self.preview.cast = [None; 2];
    }

    pub(super) fn invalidate_body_pair(&mut self) {
        self.preview.coats_requested = false;
        if self.preview.body_pair != Pair::Automatic {
            self.preview.body_pair = Pair::Reselect;
            self.preview.cast = [None; 2];
        }
    }

    pub(super) fn select_body_pair(&mut self) -> Result<(), &'static str> {
        self.reconcile_preview();
        if self.preview.playing.is_some() {
            return Err("Cancel the active preview first");
        }
        // Suppress automatic casting even if this request fails. A subsequent
        // Play must never silently substitute a different actor.
        self.require_explicit_pair();
        let pair = self
            .body_pair()
            .ok_or("Select an available nearby NPC first")?;
        if self.preview.scene.is_none() {
            self.select_scene(false);
        }
        if self.preview.scene.is_none() {
            return Err("Load an open-ground pair scene");
        }
        self.preview.body_pair = Pair::Selected(pair);
        self.preview.cast = pair.map(|target| {
            self.main_snapshot
                .actors
                .iter()
                .find(|a| target.matches(a))
                .map(|actor| self.fit_target(actor))
        });
        if let Some(index) = self
            .menu_host
            .tabs()
            .iter()
            .position(|t| t.id_hash == hash_canonical_str(TAB))
        {
            self.ui_ctrl.drawer.clear_search();
            self.ui_ctrl.drawer.selected_tab = index;
            self.ui_ctrl.drawer.selected_item = 0;
            self.ui_ctrl.drawer.scroll_offset = 0;
        }
        Ok(())
    }

    fn measured_biped(&self, actor: &ActorSnapshot) -> bool {
        // Check the raw rotation before rotation_quat can substitute identity.
        let usable = |t: &TransformPod| {
            let norm_sq = t.rotation.iter().map(|q| q * q).sum::<f32>();
            t.position_vec3().is_finite() && norm_sq.is_finite() && norm_sq > 1e-8
        };
        let bones = self.main_snapshot.bones_for(actor);
        actor
            .flags
            .contains(ActorStateFlags::BONES_LIVE_WORLD_SPACE)
            && !actor.flags.intersects(
                ActorStateFlags::DEAD | ActorStateFlags::DOWNED | ActorStateFlags::RAGDOLL,
            )
            && actor.health_norm.is_finite()
            && actor.health_norm > 0.0
            && actor.skeleton.arm_span_mm > 0
            && actor.skeleton.pelvis_height_mm > 0
            && usable(&actor.root)
            && backlot_bridge::RAGE9_BIPED_V1_BONES.iter().all(|&(_, id)| {
                bones
                    .iter()
                    .find(|(bone, _)| *bone == id)
                    .is_some_and(|(_, t)| usable(t))
            })
    }

    fn coats_available(&self) -> bool {
        if self.native_mesh_pending() { return false; }
        let snap = self.manifests.current();
        matches!(self.preview.body_pair, Pair::Selected(pair) if self.body_pair() == Some(pair))
            && self.preview.scene.is_some_and(|(hash, generation)| {
                generation == snap.generation
                    && backlot_stage::runner::outerwear::configured(&snap, hash)
            })
    }

    fn play_preview(&mut self) -> Result<SceneInstanceId, &'static str> {
        self.reconcile_preview();
        let snap = self.manifests.current();
        let name = self
            .preview
            .scene
            .filter(|(_, g)| *g == snap.generation)
            .and_then(|(key, _)| snap.scenes.get(&key))
            .map_or("", |scene| scene.display_name.as_str());
        let actors = self
            .preview
            .cast
            .map(|m| m.map_or(EntityHandle::INVALID, |a| a.handle));
        let event = bodies::Event::new("preview_scene", "Preview", "Started", actors, name);
        let result = self.start_preview_cast(event);
        self.log_body_event(match result {
            Ok(_) => event,
            Err(reason) => bodies::Event::new("preview_scene", "Rejected", reason, actors, name),
        });
        result
    }

    fn start_preview_cast(
        &mut self,
        event: bodies::Event,
    ) -> Result<SceneInstanceId, &'static str> {
        let requested = std::mem::take(&mut self.preview.coats_requested);
        self.playback_ready()?;
        if self.preview.recovery.is_some() {
            return Err("Retry outfit restoration before playing");
        }
        if self.preview.cleanup.pair.is_some() {
            return Err("Waiting for previous actor release");
        }
        if self.safe_mode_active || self.preview.playing.is_some() {
            return Err("Exit safe mode or cancel the current preview");
        }
        if self.has_test_actor() && !matches!(self.preview.body_pair, Pair::Selected(_)) {
            return Err("Choose Use selected pair in Bodies");
        }
        let snap = self.manifests.current();
        let (hash, generation) = self
            .preview
            .scene
            .ok_or("Select an open-ground pair scene")?;
        let scene = snap
            .scenes
            .get(&hash)
            .filter(|s| generation == snap.generation && supported(s))
            .ok_or("Packs changed. Select the scene again")?;
        let shared_origin = scene.tags.iter().any(|tag| tag == "shared_origin");
        let pinned = match self.preview.body_pair {
            Pair::Automatic if shared_origin => return Err("Choose Use selected pair in Bodies"),
            Pair::Automatic => None,
            Pair::Selected(pair) if self.body_pair() == Some(pair) => Some(pair),
            _ => return Err("Reselect the pair in Bodies"),
        };
        let a = self.member(0).ok_or("Reselect initiator")?;
        let b = self.member(1).ok_or("Reselect target")?;
        if a.handle.raw == b.handle.raw
            || !self.available(a, scene)
            || !self.available(b, scene)
            || a.interior_id != b.interior_id
            || a.root.position_vec3().distance(b.root.position_vec3()) > range(scene)
        {
            return Err("Choose two available actors nearby on open ground");
        }

        if shared_origin && (!self.measured_biped(a) || !self.measured_biped(b)) {
            return Err("Wait for both full-body poses and reselect the pair");
        }
        let actors = [a.handle, b.handle];
        self.runner.admission.scene(&snap, hash, actors)?;
        self.dress_before_scene()?;
        let prepared = shared_origin.then(|| backlot_stage::runner::SharedPreview::prepare(
            &snap, hash, &self.bclip_library, &self.main_snapshot, actors,
        )).transpose()?;
        let mut leases = [0; 2];
        for (i, actor) in actors.into_iter().enumerate() {
            let Some(id) = self.leases.acquire(
                actor,
                hash_canonical_str(TAB),
                LeaseScope::FullBodyScene,
                i32::MIN,
                None,
                EmergencyReleaseMask::default(),
                &mut self.pending_init_cmds,
            ) else {
                for &held in &leases[..i] {
                    self.leases.release(held, &mut self.pending_init_cmds);
                }
                return Err("An actor is busy");
            };
            leases[i] = id;
        }
        let bindings = ROLES.map(String::from).into_iter().zip(actors).collect();
        let started = match prepared {
            Some(pair) => self.runner.start_shared_preview(
                &mut self.manifests, pair, bindings, &mut self.pending_init_cmds,
            ),
            None => self.runner.start_preview(
                &mut self.manifests, hash, bindings, &mut self.pending_init_cmds,
            ),
        };
        let Some(id) = started.and_then(|sid| self.dispatch_scene_start(sid, hash)) else {
            for held in leases {
                self.leases.release(held, &mut self.pending_init_cmds);
            }
            return Err("Scene start rejected");
        };
        let coats = if requested && !self.native_mesh_pending() && shared_origin && pinned.is_some_and(|pair| {
            pair.iter().enumerate().all(|(slot, t)| {
                actors.contains(&t.handle) && self.pair_member_current(*t, slot)
            })
        }) {
            self.runner.active_scene(id).and_then(|active| {
                let mut ordered = actors;
                if scene.roles.first()?.slot != ROLES[0] {
                    ordered.swap(0, 1);
                }
                active.permits_outerwear(ordered).then(|| Transaction::start(
                    active, ordered, [Some(Category::Coat); 2], &mut Wardrobe(&mut self.bridge, actors.map(Some)),
                ))
            })
        } else {
            None
        };
        let last_restore = coats.as_ref().filter(|tx| tx.status() == Status::Pending)
            .map(|_| self.last_tick);
        self.preview.playing = Some(Playing {
            event,
            coats,
            last_restore,
            id,
            leases,
            pinned,
            shared_origin,
            original_clock: None,
        });
        Ok(id)
    }

    // A matching engine handle alone cannot establish ownership of a pinned pair.
    pub(super) fn preview_cast_verified(&self, id: SceneInstanceId) -> bool {
        self.preview.playing.as_ref()
            .filter(|playing| playing.id == id)
            .and_then(|playing| playing.pinned)
            .is_none_or(|pair| pair.into_iter().enumerate().all(|(i, t)| self.pair_member_current(t, i)))
    }

    // Validate the bindings captured at Play, independent of subsequent menu
    // changes and role swaps. Abort is immediate (no fading release). Let the
    // remaining actor and global scene resources unwind normally.
    pub(super) fn validate_playing_pair(&mut self) {
        self.retry_preview_cleanup();
        self.recover_coats(false);
        let Some(playing) = self.preview.playing.as_ref() else {
            return;
        };
        let Some(pair) = playing.pinned else { return };
        let id = playing.id;
        let valid = [
            self.pair_member_current(pair[0], 0),
            self.pair_member_current(pair[1], 1),
        ];
        // Pose loss still permits cleanup on the original actor. Only identity
        // loss should suppress the release commands below.
        if valid == [true; 2]
            && (!playing.shared_origin
                || pair.iter().all(|target| {
                    self.main_snapshot
                        .actors
                        .iter()
                        .find(|a| target.matches(a))
                        .is_some_and(|a| self.measured_biped(a))
                }))
        {
            return;
        }
        self.invalidate_body_pair();
        // Discard pending playback first. Only abort/lease output can be retried.
        for (slot, target) in pair.iter().enumerate() {
            if !valid[slot] {
                for pending in [&mut self.pending_init_cmds, &mut self.cmd_scratch] {
                    self.preview.cleanup.commands.extend(pending.extract_if(.., |cmd| {
                        matches!(cmd, SceneCommand::RestoreActorAppearance { actor, .. }
                            if *actor == target.handle)
                    }));
                    pending.retain(|cmd| !targets_actor(cmd, target.handle));
                }
            }
        }
        self.abort_scene(id);
        self.preview.cleanup.pair = Some(pair);
        self.preview.cleanup.commands.extend(self.pending_init_cmds.extract_if(.., |cmd| {
            pair.iter().enumerate().any(|(slot, t)| !valid[slot] && targets_actor(cmd, t.handle))
        }));
        self.retry_preview_cleanup();
    }

    fn retry_preview_cleanup(&mut self) {
        let Some(pair) = self.preview.cleanup.pair else { return };
        let owners = pair.map(|target| self.same_body_owner(target));
        let cleanup = &mut self.preview.cleanup;
        // A pairwise release may outlive either owner. Check both again before
        // replay, but never block a proven actor's independent shell/AI release.
        cleanup.commands.retain(|cmd| {
            // Movement is valid for one snapshot only, even if the original owner returns.
            if matches!(cmd, SceneCommand::SetActorRootTransform { .. }
                | SceneCommand::NavigateToAnchor { .. }
                | SceneCommand::SetEuphoriaVelocityHandoff { .. }) {
                return false;
            }
            let retired = pair.iter().enumerate().any(|(i, t)| {
                owners[i] == Some(false) && targets_actor(cmd, t.handle)
            });
            if retired {
                if let SceneCommand::RestoreActorAppearance { actor, scene } = cmd {
                    self.bridge.discard_appearance_snapshot(*actor, *scene);
                }
            }
            !retired
        });
        self.pending_init_cmds.extend(cleanup.commands.extract_if(.., |cmd| {
            pair.iter().enumerate().all(|(i, t)| {
                owners[i] == Some(true) || !targets_actor(cmd, t.handle)
            })
        }));
        if cleanup.commands.is_empty() {
            cleanup.pair = None;
        }
    }

    pub(super) fn forget_preview_cleanup(&mut self) {
        // Safety-gate trip. Even readback would touch a protected session.
        if let Some(playing) = &mut self.preview.playing {
            playing.coats = None;
            playing.last_restore = None;
        }
        self.preview.coats_requested = false;
        self.preview.recovery = None;
        self.preview.cleanup.pair = None;
        for cmd in self.preview.cleanup.commands.drain(..) {
            if let SceneCommand::RestoreActorAppearance { actor, scene } = cmd {
                self.bridge.discard_appearance_snapshot(actor, scene);
            }
        }
    }

    pub(super) fn drain_preview_for_save(&mut self) {
        // No subsequent tick is guaranteed on save, shutdown or hot reload.
        self.reconcile_preview_inner(true);
    }

    pub(super) fn reconcile_preview(&mut self) {
        self.reconcile_preview_inner(false);
    }

    fn coat_owners(
        &mut self,
        pair: [bodies::Target; 2],
        tx: &mut Transaction<ExactOutfit>,
    ) -> [Option<EntityHandle>; 2] {
        pair.map(|t| match self.same_body_owner(t) {
            Some(false) => {
                tx.retire(t.handle);
                None
            }
            Some(true) if self.main_snapshot.actors.iter().any(|a| t.matches(a)) => Some(t.handle),
            _ => None,
        })
    }

    pub(super) fn preview_release_pending(&self) -> bool {
        !self.preview.cleanup.commands.is_empty()
    }

    pub(super) fn coat_restore_pending(&self) -> bool {
        self.preview.recovery.is_some() || self.preview.playing.as_ref().is_some_and(|playing| {
            playing.coats.as_ref().is_some_and(|tx| {
                playing.last_restore.is_some() || matches!(tx.status(), Status::Pending | Status::Failed)
                    || self.runner.active_scene(playing.id).is_none()
            })
        })
    }

    pub(super) fn preview_recovery_pending(&self) -> bool {
        self.preview.cleanup.pair.is_some() || self.preview_release_pending() || self.coat_restore_pending()
    }

    fn recover_coats(&mut self, retry: bool) {
        let Some((pair, mut tx)) = self.preview.recovery.take() else { return };
        let owners = self.coat_owners(pair, &mut tx);
        if !tx.unresolved() {
            return;
        }
        if retry {
            if tx.retry(&mut Wardrobe(&mut self.bridge, owners)) == Status::Restored {
                self.push_toast_info("Preview", "Original outfits verified");
                return;
            }
            self.push_toast_warning("Preview", "Outfit restoration still unverified");
        }
        self.preview.recovery = Some((pair, tx));
    }

    fn reconcile_preview_inner(&mut self, drain: bool) {
        if drain && self.preview.recovery.is_some() {
            self.recover_coats(true);
        }
        let Some(playing) = self.preview.playing.as_mut() else {
            return;
        };
        let ended = self.runner.active_scene(playing.id).is_none();
        if ended || self.runner.active_count() > 1 {
            if let Some((paused, rate)) = playing.original_clock.take() {
                self.runner.set_paused(false); // discard a queued single-step
                self.runner.set_paused(paused);
                self.runner.set_playback_rate(rate);
            }
        }
        if let Some(tx) = playing.coats.as_mut() {
            if (ended && tx.status() == Status::Active) || tx.status() == Status::Pending {
                if !drain && playing.last_restore == Some(self.last_tick) {
                    return;
                }
                playing.last_restore = Some(self.last_tick);
                let pair = playing.pinned.expect("coat transaction requires selected pair");
                let mut tx = playing.coats.take().unwrap();
                let owners = self.coat_owners(pair, &mut tx);
                let mut wardrobe = Wardrobe(&mut self.bridge, owners);
                let mut status = tx.finish(&mut wardrobe);
                while drain && status == Status::Pending {
                    status = tx.finish(&mut wardrobe);
                }
                if status == Status::Pending {
                    self.preview.playing.as_mut().unwrap().coats = Some(tx);
                    return;
                }
                if status == Status::Failed {
                    self.preview.recovery = Some((pair, tx));
                    self.push_toast_warning("Preview", "Outfit restoration failed. Use Retry outfits.");
                } else {
                    self.push_toast_info("Preview", "Restoration finished for remaining owners");
                }
            }
        }
        if ended {
            let playing = self.preview.playing.take().unwrap();
            self.log_body_event(playing.event.outcome("Ended"));
            // Retries can outlive the original abort's ownership filter. Check
            // even delayed AI unlocks against the pinned identities again.
            if let Some(pair) = playing.pinned.filter(|_| playing.last_restore.is_some()) {
                self.preview.cleanup.pair = Some(pair);
                for id in playing.leases {
                    self.leases.release(id, &mut self.preview.cleanup.commands);
                }
                self.retry_preview_cleanup();
            } else {
                for id in playing.leases {
                    self.leases.release(id, &mut self.pending_init_cmds);
                }
            }
        }
    }

    pub(super) fn allow_creator_playback(&mut self, action: &CreatorOverlayAction) -> bool {
        use CreatorOverlayAction::*;
        self.reconcile_preview();
        match action {
            TogglePause | StepFrame | SetPlaybackRate(_) => {
                if self.runner.active_count() > usize::from(self.preview.playing.is_some()) {
                    return false;
                }
                if let Some(p) = &mut self.preview.playing {
                    p.original_clock
                        .get_or_insert((self.runner.is_paused(), self.runner.playback_rate()));
                }
                true
            }
            JumpToNode { scene_id, .. } => {
                self.preview_instance().is_none_or(|sid| sid == *scene_id)
            }
            SetPhaseWarp(_) => self.preview_instance().is_some() || self.runner.active_count() <= 1,
            _ => true,
        }
    }

    pub(super) fn creator_timeline(&mut self) -> Option<(SceneInstanceId, String, f32)> {
        let Some(id) = self.preview_instance() else {
            return self.runner.primary_scene_timeline();
        };
        let active = self.runner.active_scene(id)?;
        let node = active
            .snapshot
            .scenes
            .get(&active.scene_hash)?
            .nodes
            .iter()
            .find(|n| n.id == active.current_node_id)?;
        self.ui_ctrl.creator.timeline.phase_warp_profile = active.phase_warp_profile.as_u8();
        Some((
            id,
            node.id.clone(),
            (active.node_elapsed_sec / node.duration_sec.max(1e-6)).clamp(0.0, 1.0),
        ))
    }

    fn role_label(&self, slot: usize) -> String {
        let Some(actor) = self.member(slot) else {
            return if self.preview.cast[slot].is_some() {
                "Missing - reselect"
            } else {
                "Select actor"
            }
            .into();
        };
        let name = if actor.handle == self.main_snapshot.player_handle {
            "Player".to_owned()
        } else {
            format!("NPC #{}", actor.handle.raw)
        };
        match self.player_distance(actor) {
            Some(d) => format!("{name}  {d:.1} m"),
            None => format!("{name}  unavailable"),
        }
    }

    pub(super) fn register_preview_tab(&mut self, owner_id: u64) {
        let tab_id_hash = hash_canonical_str(TAB);
        if self
            .menu_host
            .register_tab(MenuTab {
                id_hash: tab_id_hash,
                owner_id,
                title: "Preview".into(),
                priority: -101,
            })
            .is_err()
        {
            return;
        }
        if self.preview.scene.is_none() {
            self.select_scene(false);
        }
        let snap = self.manifests.current();
        if self.preview.body_pair == Pair::Automatic
            && self.preview.cast == [None; 2]
            && self.preview_instance().is_none()
        {
            if let Some(scene) = self
                .preview
                .scene
                .filter(|(_, g)| *g == snap.generation)
                .and_then(|(h, _)| snap.scenes.get(&h))
            {
                self.cycle_role(0, scene);
                self.cycle_role(1, scene);
            }
        }
        let name = match self.preview.scene {
            Some((h, g)) if g == snap.generation => snap
                .scenes
                .get(&h)
                .map_or("Unavailable", |s| s.display_name.as_str()),
            Some(_) => "Packs changed - reselect",
            None => "Load an open-ground pair",
        };
        let active = self.preview_instance();
        let rows = [
            ("Scene", name.to_owned()),
            ("Initiator", self.role_label(0)),
            ("Target", self.role_label(1)),
            (
                "Play",
                if active.is_some() {
                    "Playing"
                } else {
                    "Open ground"
                }
                .into(),
            ),
            (
                if active.is_none() && self.preview.recovery.is_some() { "Retry outfits" } else { "Cancel" },
                active.map_or_else(|| {
                    if self.preview.recovery.is_some() {
                        "Recovery needed"
                    } else if self.preview.coats_requested {
                        "Clear coat request"
                    } else {
                        "Idle"
                    }.into()
                }, |id| format!("Preview #{id}")),
            ),
            ("Swap roles", "Initiator / Target".into()),
            ("Temporary coats", match self.preview.playing.as_ref().and_then(|p| p.coats.as_ref()) {
                Some(tx) if tx.status() == Status::Active => "Removed",
                Some(tx) if tx.status() == Status::Pending => "Restoring",
                Some(tx) if tx.status() == Status::Unchanged => "Kept - restore unavailable",
                Some(tx) if tx.status() == Status::Restored => "Originals verified",
                Some(tx) if tx.status() == Status::Failed => "Restore failed",
                _ if self.preview.recovery.is_some() => "Retry outfits",
                _ if !self.coats_available() => "Unavailable",
                _ if self.preview.coats_requested => "Remove for next Play",
                _ => "Keep",
            }.into()),
        ];
        for (i, (label, value)) in rows.into_iter().enumerate() {
            let id_hash = hash_canonical_str(ACTIONS[i]);
            if self
                .menu_host
                .register_item(MenuItem {
                    id_hash,
                    owner_id,
                    tab_id_hash,
                    label: label.into(),
                    value: MenuValue::Action,
                    priority: 100 - i as i32,
                })
                .is_ok()
            {
                self.menu_host.set_item_value_label(id_hash, value);
            }
        }
    }

    pub(super) fn handle_preview_action(&mut self, item: u64) -> bool {
        let Some(i) = ACTIONS
            .iter()
            .position(|key| hash_canonical_str(key) == item)
        else {
            return false;
        };
        self.reconcile_preview();
        match i {
            4 => {
                // Cancel also revokes a one-use request before any scene exists.
                self.preview.coats_requested = false;
                if let Some(id) = self.preview_instance() {
                    if let Some(playing) = self.preview.playing.as_ref() {
                        self.log_body_event(playing.event.outcome("Cancel requested"));
                    }
                    self.abort_scene(id);
                } else {
                    self.recover_coats(true);
                }
            }
            _ if self.preview.playing.is_some() => {
                self.push_toast_warning("Preview", "Cancel before changing the cast")
            }
            0 => self.select_scene(true),
            5 => {
                self.preview.coats_requested = false;
                self.preview.cast.swap(0, 1);
            }
            6 if self.preview.recovery.is_some() => {
                self.preview.coats_requested = false;
                self.push_toast_warning("Preview", "Retry outfit restoration before playing");
            }
            6 if self.coats_available() => {
                self.preview.coats_requested = !self.preview.coats_requested;
            }
            6 => {
                self.preview.coats_requested = false;
                self.push_toast_warning("Preview", "Choose a selected pair and a configured adult scene");
            }
            1 | 2 if self.has_test_actor() => {
                self.push_toast_warning("Preview", "Use selected pair in Bodies, then Swap")
            }
            1 | 2 => {
                let snap = self.manifests.current();
                if let Some(scene) = self
                    .preview
                    .scene
                    .filter(|(_, g)| *g == snap.generation)
                    .and_then(|(h, _)| snap.scenes.get(&h))
                {
                    self.preview.coats_requested = false;
                    self.preview.body_pair = Pair::Automatic;
                    self.cycle_role(i - 1, scene);
                } else {
                    self.push_toast_warning("Preview", "Select a scene first");
                }
            }
            _ => {
                let requested = self.preview.coats_requested;
                match self.play_preview() {
                    Ok(id) => {
                        let status = self.preview.playing.as_ref()
                            .and_then(|p| p.coats.as_ref()).map(Transaction::status);
                        let reason = match status {
                            Some(Status::Active) => " Temporary coats removed.",
                            Some(Status::Pending) => " Coat change failed. Restoring outfits.",
                            Some(Status::Restored) => " Coat change failed. Originals verified.",
                            Some(Status::Failed) => " Outfit restoration failed.",
                            Some(Status::Unchanged) => " Clothing kept. Exact restoration unavailable.",
                            None if requested => " Clothing kept. Scene does not permit temporary coats.",
                            None => "",
                        };
                        self.push_toast_info("Preview", format!("Playing #{id}.{reason}"));
                    }
                    Err(reason) => self.push_toast_warning("Preview", reason),
                }
            }
        }
        true
    }
}

// Actor-scoped commands from SceneRunner start/abort and lease release must
// not reach an entity that inherited the previous cast member's raw handle.
pub(super) fn targets_actor(cmd: &SceneCommand, retired: EntityHandle) -> bool {
    use SceneCommand::*;
    match cmd {
        SnapshotActorAppearance { actor, .. }
        | RestoreActorAppearance { actor, .. }
        | SetAmbientAiLock { actor, .. }
        | SetKinematicSceneShell { actor, .. }
        | ExtractFromScenario { actor, .. }
        | NavigateToAnchor { actor, .. }
        | CancelNavigation { actor }
        | PlayLayeredClip { actor, .. }
        | StopLayeredClip { actor, .. }
        | SetTwoBoneIkPin { actor, .. }
        | SetSixDofEffector { actor, .. }
        | SetPelvisOffset { actor, .. }
        | SetEuphoriaStiffness { actor, .. }
        | SetGazeTarget { actor, .. }
        | SetFacialExpression { actor, .. }
        | SetPlaybackRate { actor, .. }
        | ApplyBonePoseOverrides { actor, .. }
        | AttachProp { actor, .. }
        | DetachProp { actor, .. }
        | TriggerAudioCue { actor, .. }
        | SwapVariation { actor, .. }
        | SetGarmentState { actor, .. }
        | ApplyGarmentAction { actor, .. }
        | ResetActorCloth { actor, .. }
        | SetPedIkControl { actor, .. }
        | SetEuphoriaVelocityHandoff { actor, .. }
        | SetWearableProp { actor, .. }
        | SetLethalInterception { actor, .. }
        | SetFirstPersonHeadVisibility { actor, .. }
        | SetActorRootTransform { actor, .. } => *actor == retired,
        SetPairwiseNoCollision { a, b, .. }
        | SetBidirectionalPacify { a, b, .. }
        | InjectClothColliders {
            target_actor: a,
            source_actor: b,
            ..
        }
        | TriggerNativeWitnessAlert {
            witness: a,
            subject: b,
            ..
        } => *a == retired || *b == retired,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::MockBridge;

    fn fixture() -> (RuntimeHost<MockBridge>, EntityHandle) {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
        let mut pack = backlot_stage::parse_manifest_toml(
            &std::fs::read_to_string(base.join("manifest.toml")).unwrap(),
        )
        .unwrap();
        // A disjoint, prop-free loop with the same known-good clip.
        let mut solo = pack.scenes[0].clone();
        solo.id = "solo".into();
        solo.roles.truncate(1);
        let node = &mut solo.nodes[0];
        node.clips.truncate(1);
        node.postures.remove("target");
        node.contacts.clear();
        node.keyframes.clear();
        node.duration_sec = 60.0;
        pack.scenes.push(solo);

        let mut bridge = MockBridge::new(1.0 / 60.0);
        let mut spawn = |seed, x| {
            bridge.spawn_actor(
                seed,
                TransformPod {
                    position: [x, 0.0, 0.0],
                    ..TransformPod::IDENTITY
                },
                SkeletonMetrics::preset_average(),
                seed == 1,
            )
        };
        spawn(1, 0.0);
        spawn(2, 0.8);
        let extra = spawn(3, 4.0);
        let mut host = RuntimeHost::new(bridge, &[pack]);
        host.bclip_library_mut()
            .load_dir_for_pack("backlot.poc.tonic-care", &base, "clips")
            .unwrap();
        assert!(host.guarded_tick(1));
        host.sync_builtin_system_tabs();
        assert_eq!(host.member(0).unwrap().actor_seed, 1);
        assert_eq!(host.member(1).unwrap().actor_seed, 2);
        (host, extra)
    }

    fn solo(host: &mut RuntimeHost<MockBridge>, actor: EntityHandle) -> SceneInstanceId {
        host.start_scene(
            hash_canonical_str("backlot.poc.tonic-care:solo"),
            BTreeMap::from([("initiator".into(), actor)]),
            None,
        )
        .unwrap()
    }

    #[test]
    fn stable_cast_rejects_replacement_duplicate_and_busy_roles() {
        let (mut h, _) = fixture();
        let picked = h.preview.cast;
        assert!(h.handle_preview_action(hash_canonical_str(ACTIONS[5])));
        assert_eq!(h.preview.cast, [picked[1], picked[0]]);
        assert!(h.handle_preview_action(hash_canonical_str(ACTIONS[5])));
        assert_eq!(h.preview.cast, picked);
        h.main_snapshot.actors.reverse();
        let target = h
            .main_snapshot
            .actors
            .iter()
            .position(|a| a.actor_seed == 2)
            .unwrap();
        h.main_snapshot.actors[target].root.position[0] = 6.0;
        h.sync_builtin_system_tabs();
        assert_eq!(picked, h.preview.cast);
        h.main_snapshot.actors[target].handle.gen += 1;
        assert!(h.play_preview().is_err());
        h.main_snapshot.actors[target].handle.gen -= 1;
        h.main_snapshot.actors[target].actor_seed = 88;
        assert!(h.play_preview().is_err());
        h.main_snapshot.actors[target].actor_seed = 2;
        h.main_snapshot.actors[target].flags |= ActorStateFlags::IN_COMBAT;
        assert!(h.play_preview().is_err());
        h.main_snapshot.actors[target].flags = ActorStateFlags::empty();
        h.main_snapshot.actors[target].root.position[0] = 9.0;
        assert!(h.play_preview().is_err());
        h.preview.cast[1] = picked[0];
        assert!(h.play_preview().is_err());
        h.preview.cast = picked;
        h.main_snapshot.actors[target].root.position[0] = 0.8;
        h.preview.scene.as_mut().unwrap().1 += 1;
        assert!(h.play_preview().is_err());
        assert_eq!(h.runner.active_count(), 0);
        assert_eq!(h.leases.active_count(), 0);
    }

    #[test]
    fn preview_blocks_wardrobe_from_creator_ipc_plugins_and_earlier_queue() {
        let (mut h, extra) = fixture();
        let player = h.main_snapshot.player_handle;
        let partner = h.member(1).unwrap().handle;
        let action = |actor| DeferredPluginAction::SetGarmentState { actor, slot: 3, state: 1 };
        h.apply_deferred_actions_into(vec![action(player)], 1, false);
        h.play_preview().unwrap();
        h.ui_ctrl.creator.push_action(CreatorOverlayAction::CycleGarmentState { slot: 3, state: 2 });
        h.process_creator_overlay_actions();
        let batch = DrainedIpcDevtools {
            garments: vec![(u64::from(partner.raw), 3, 1)],
            ..Default::default()
        };
        assert_eq!(h.apply_ipc_devtools_batch(batch, &BacklotPaths::resolve(".", None)), 0);
        h.apply_deferred_actions_into(vec![action(partner), action(extra)], 1, false);
        assert!(h.garment_states.is_empty());
        assert!(h.guarded_tick(2));
        for actor in [player, partner] {
            assert_eq!(h.bridge.actor_garment_state(actor, 3), None);
            assert!(!h.garment_states.contains_key(&(actor, 3)));
        }
        assert_eq!(h.garment_states.get(&(extra, 3)), Some(&1));
        assert!(h.reported_ops().is_unsupported(BridgeOp::PreviewAppearanceLocked));
    }

    #[test]
    fn play_cancel_twice_preserves_another_scene_and_cleans_up() {
        let (mut h, extra) = fixture();
        let other = solo(&mut h, extra);
        h.runner.set_playback_rate(1.2);
        for t in 2..65 {
            assert!(h.guarded_tick(t));
        }
        let baseline = (
            h.bridge.ai_locked_count(),
            h.bridge.unclosed_appearance_snapshots(),
        );
        assert_eq!(baseline.1, 1); // Only the ordinary solo scene owns an outfit.
        let mut previous = None;
        for start in [65, 166] {
            let before = h.runner.node_elapsed_sec(other).unwrap();
            h.menu_host
                .activate_item(hash_canonical_str(ACTIONS[3]))
                .unwrap();
            assert!(h.guarded_tick(start));
            let id = h.preview_instance().unwrap();
            assert_ne!(Some(id), previous);
            previous = Some(id);
            assert_eq!(h.leases.active_count(), 2);
            assert_eq!(h.bridge.unclosed_appearance_snapshots(), 1);
            h.sync_creator_overlay_timeline();
            assert_eq!(h.ui_ctrl.creator.timeline.active_scene_id, Some(id));
            for action in [
                CreatorOverlayAction::TogglePause,
                CreatorOverlayAction::StepFrame,
                CreatorOverlayAction::SetPlaybackRate(0.2),
            ] {
                h.ui_ctrl.creator.push_action(action);
            }
            h.process_creator_overlay_actions();
            for t in start + 1..start + 100 {
                assert!(h.guarded_tick(t));
                assert!(!h.runner.is_paused());
                assert_eq!(h.runner.playback_rate(), 1.2);
            }
            assert_eq!(h.bridge.active_prop_count(), 1);
            assert!(h.runner.node_elapsed_sec(other).unwrap() > before);
            let elapsed = h.runner.node_elapsed_sec(id);
            let lines = h.inspector.lines().expect("preview tick captured");
            assert!(lines[0].contains("pre-command snapshot"));
            assert!(lines[0].contains(&format!("t{} ", start + 99)));
            for vk in [0x24, 0x21, 0x22, 0x09] {
                assert!(h.inspector.key(vk));
            }
            assert_eq!(h.runner.node_elapsed_sec(id), elapsed);
            assert_eq!(h.bridge.active_prop_count(), 1);
            h.menu_host
                .activate_item(hash_canonical_str(ACTIONS[4]))
                .unwrap();
            assert!(h.guarded_tick(start + 100));
            assert_eq!(h.preview_instance(), None);
            assert!(h.runner.active_scene(other).is_some());
            assert_eq!(h.runner.active_count(), 1);
            assert_eq!(h.bridge.active_prop_count(), 0);
            assert_eq!(h.bridge.active_collision_suppressions(), 0);
            assert_eq!(h.leases.active_count(), 0);
            assert_eq!(
                (
                    h.bridge.ai_locked_count(),
                    h.bridge.unclosed_appearance_snapshots()
                ),
                baseline
            );
        }
        assert!(h.abort_scene(other));
        assert!(h.guarded_tick(267));
        assert!(h.stamped_scratch.iter().any(|s| matches!(s.command,
            SceneCommand::RestoreActorAppearance { actor, scene } if actor == extra && scene == other
        )));
        assert_eq!(h.bridge.unclosed_appearance_snapshots(), 0);
    }

    #[test]
    fn new_scene_does_not_inherit_preview_pause_or_speed() {
        let (mut h, extra) = fixture();
        let id = h.play_preview().unwrap();
        h.ui_ctrl
            .creator
            .push_action(CreatorOverlayAction::TogglePause);
        h.ui_ctrl
            .creator
            .push_action(CreatorOverlayAction::SetPlaybackRate(0.25));
        h.process_creator_overlay_actions();
        assert!(h.runner.is_paused());
        assert_eq!(h.runner.playback_rate(), 0.25);
        let other = solo(&mut h, extra);
        assert!(h.guarded_tick(2));
        assert!(!h.runner.is_paused());
        assert_eq!(h.runner.playback_rate(), 1.0);
        assert!(h.abort_scene(id));
        assert_eq!(h.leases.active_count(), 0);
        h.handle_builtin_system_action(hash_canonical_str(ACTIONS[4]));
        assert!(h.runner.active_scene(other).is_some());
    }
}
