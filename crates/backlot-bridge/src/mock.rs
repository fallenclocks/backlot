use std::collections::{BTreeMap, BTreeSet};

use crate::{
    bones::default_biped_bones,
    bridge::{AnimDictStatus, BridgeCapabilities, GameBridge},
    command_queue::{SceneCommand, StampedCommand},
    trace::{TraceFrame, TraceRecorder},
    types::{
        ActorSnapshot, ActorStateFlags, AnchorSnapshot, AnimDictHash, BonePoseOverride,
        EntityHandle, InternedId, SceneInstanceId, SkeletonMetrics, SurfaceHit, TickId,
        TransformPod, WitnessEvent, WorldSnapshot,
    },
};

#[derive(Debug, Clone)]
struct MockActor {
    snapshot: ActorSnapshot,
    bones: Vec<(u16, TransformPod)>,
}

#[derive(Debug, Clone, Copy)]
struct NavGoal {
    target_world: [f32; 3],
    stop_radius_m: f32,
    speed_mps: f32,
}

/// Deterministic headless `GameBridge` implementation for CI, macOS development,
/// IK proportion-delta stress testing, and streaming-budget leak verification.
#[derive(Debug)]
pub struct MockBridge {
    fixed_dt_sec: f32,
    next_raw_id: u32,
    actors: BTreeMap<u32, MockActor>,
    anchors: BTreeMap<u64, AnchorSnapshot>,
    player_handle: EntityHandle,
    /// Streaming dict ledger: dict -> (refcount, ticks_until_loaded)
    dict_streaming: BTreeMap<AnimDictHash, (u32, u8)>,
    streaming_delay_ticks: u8,
    /// Active appearance snapshots: (actor_handle, scene_id)
    active_appearance_snapshots: BTreeSet<(EntityHandle, SceneInstanceId)>,
    /// Suppressed pairwise collisions (canonical sorted pair)
    suppressed_collisions: BTreeSet<(EntityHandle, EntityHandle)>,
    /// Actors with ambient AI locked
    ai_locked_actors: BTreeSet<EntityHandle>,
    /// Active Stage 1 locomotion goals simulated deterministically per tick
    active_nav: BTreeMap<EntityHandle, NavGoal>,
    /// Active cinematic cameras keyed by scene instance
    active_cameras: BTreeSet<SceneInstanceId>,
    /// High-water clear tick per scene instance to guard against out-of-order stale camera sets
    cleared_camera_ticks: BTreeMap<SceneInstanceId, TickId>,
    /// Attached props keyed by `(actor_handle, scene_id, prop_model_hash)`
    active_props: BTreeSet<(EntityHandle, SceneInstanceId, InternedId)>,
    /// Total number of non-empty positive-weight pose override batches applied
    pose_override_apply_count: u64,
    /// Last applied pose overrides per actor
    last_pose_overrides: BTreeMap<EntityHandle, Vec<BonePoseOverride>>,
    ground_z: f32,
    ground_normal: [f32; 3],
    pending_witnesses: Vec<WitnessEvent>,
    recorder: Option<TraceRecorder>,
    last_snapshot_hash: u64,
}

impl Default for MockBridge {
    fn default() -> Self {
        Self::new(1.0 / 60.0)
    }
}

impl MockBridge {
    pub fn new(fixed_dt_sec: f32) -> Self {
        Self {
            fixed_dt_sec,
            next_raw_id: 1,
            actors: BTreeMap::new(),
            anchors: BTreeMap::new(),
            player_handle: EntityHandle::INVALID,
            dict_streaming: BTreeMap::new(),
            streaming_delay_ticks: 1,
            active_appearance_snapshots: BTreeSet::new(),
            suppressed_collisions: BTreeSet::new(),
            ai_locked_actors: BTreeSet::new(),
            active_nav: BTreeMap::new(),
            active_cameras: BTreeSet::new(),
            cleared_camera_ticks: BTreeMap::new(),
            active_props: BTreeSet::new(),
            pose_override_apply_count: 0,
            last_pose_overrides: BTreeMap::new(),
            ground_z: 0.0,
            ground_normal: [0.0, 0.0, 1.0],
            pending_witnesses: Vec::new(),
            recorder: None,
            last_snapshot_hash: 0,
        }
    }

    pub fn enable_trace_recording(&mut self) {
        self.recorder = Some(TraceRecorder::new());
    }

    pub fn trace_recorder(&self) -> Option<&TraceRecorder> {
        self.recorder.as_ref()
    }

    pub fn set_streaming_delay_ticks(&mut self, ticks: u8) {
        self.streaming_delay_ticks = ticks;
    }

    /// Set a simulated terrain normal for slope-clearance testing.
    pub fn set_ground_normal(&mut self, normal: [f32; 3]) {
        let len = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
        if len > 1e-5 {
            self.ground_normal = [normal[0] / len, normal[1] / len, normal[2] / len];
            for actor in self.actors.values_mut() {
                actor.snapshot.ground_normal = self.ground_normal;
            }
        }
    }

    /// Spawn a deterministic mock actor with explicit `SkeletonMetrics` (e.g., 5'0" or 6'5").
    pub fn spawn_actor(
        &mut self,
        actor_seed: u64,
        root: TransformPod,
        skeleton: SkeletonMetrics,
        is_player: bool,
    ) -> EntityHandle {
        let raw = self.next_raw_id;
        self.next_raw_id += 1;
        let handle = EntityHandle::new(raw, 1);

        let flags = if is_player {
            self.player_handle = handle;
            ActorStateFlags::IS_PLAYER
        } else {
            ActorStateFlags::empty()
        };

        let snapshot = ActorSnapshot {
            handle,
            actor_seed,
            archetype_hash: 0x1000,
            root,
            velocity: [0.0, 0.0, 0.0],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton,
            bone_slice: (0, 0),
            flags,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
        };

        self.actors.insert(
            raw,
            MockActor {
                snapshot,
                bones: default_biped_bones(root, skeleton),
            },
        );
        handle
    }

    /// Override an actor's bone transforms at runtime (debug test hook).
    pub fn set_actor_bones(
        &mut self,
        handle: EntityHandle,
        bones: Vec<(u16, TransformPod)>,
    ) -> bool {
        if let Some(actor) = self.actors.get_mut(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                actor.bones = bones;
                return true;
            }
        }
        false
    }

    /// Override an actor's live skeleton proportions at runtime (debug test hook).
    pub fn override_skeleton(&mut self, handle: EntityHandle, skeleton: SkeletonMetrics) -> bool {
        if let Some(actor) = self.actors.get_mut(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                actor.snapshot.skeleton = skeleton;
                return true;
            }
        }
        false
    }

    /// Override an actor's state flags at runtime (debug test hook).
    pub fn set_actor_flags(&mut self, handle: EntityHandle, flags: ActorStateFlags) -> bool {
        if let Some(actor) = self.actors.get_mut(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                actor.snapshot.flags = flags;
                return true;
            }
        }
        false
    }

    /// Queue a witness observation for the next captured snapshot.
    pub fn push_witness_event(&mut self, ev: WitnessEvent) {
        self.pending_witnesses.push(ev);
    }

    /// Despawn an actor, invalidating its generational handle so stale commands are rejected.
    pub fn despawn_actor(&mut self, handle: EntityHandle) -> bool {
        if let Some(actor) = self.actors.get(&handle.raw) {
            if actor.snapshot.handle.gen == handle.gen {
                self.actors.remove(&handle.raw);
                self.ai_locked_actors.remove(&handle);
                self.active_nav.remove(&handle);
                self.suppressed_collisions
                    .retain(|&(a, b)| a != handle && b != handle);
                self.active_props.retain(|&(actor, _, _)| actor != handle);
                self.last_pose_overrides.remove(&handle);
                return true;
            }
        }
        false
    }

    pub fn add_anchor(&mut self, anchor: AnchorSnapshot) {
        self.anchors.insert(anchor.anchor_id, anchor);
    }

    pub fn loaded_dict_count(&self) -> usize {
        self.dict_streaming.len()
    }

    pub fn unclosed_appearance_snapshots(&self) -> usize {
        self.active_appearance_snapshots.len()
    }

    pub fn active_collision_suppressions(&self) -> usize {
        self.suppressed_collisions.len()
    }

    pub fn ai_locked_count(&self) -> usize {
        self.ai_locked_actors.len()
    }

    pub fn active_camera_count(&self) -> usize {
        self.active_cameras.len()
    }

    pub fn active_prop_count(&self) -> usize {
        self.active_props.len()
    }

    pub fn pose_override_apply_count(&self) -> u64 {
        self.pose_override_apply_count
    }

    pub fn last_pose_overrides(&self, handle: EntityHandle) -> Option<&[BonePoseOverride]> {
        self.last_pose_overrides.get(&handle).map(Vec::as_slice)
    }

    fn is_valid_actor(&self, handle: EntityHandle) -> bool {
        self.actors
            .get(&handle.raw)
            .map(|a| a.snapshot.handle.gen == handle.gen)
            .unwrap_or(false)
    }

    fn canonical_pair(a: EntityHandle, b: EntityHandle) -> (EntityHandle, EntityHandle) {
        if (a.raw, a.gen) <= (b.raw, b.gen) {
            (a, b)
        } else {
            (b, a)
        }
    }
}

impl GameBridge for MockBridge {
    fn capabilities(&self) -> BridgeCapabilities {
        BridgeCapabilities {
            supports_additive_bone_masks: true,
            supports_two_bone_ik: true,
            supports_continuous_euphoria: true,
            supports_scaleform_hud: false,
        }
    }

    fn capture_snapshot(&mut self, tick: TickId, out: &mut WorldSnapshot) {
        // Advance simulated streaming countdowns deterministically each tick.
        for (_refs, remaining) in self.dict_streaming.values_mut() {
            if *remaining > 0 {
                *remaining -= 1;
            }
        }

        // Advance active Stage 1 locomotion goals deterministically.
        let dt = self.fixed_dt_sec;
        let mut arrived = Vec::new();
        for (&handle, goal) in &self.active_nav {
            if let Some(actor) = self.actors.get_mut(&handle.raw) {
                if actor.snapshot.handle.gen != handle.gen {
                    arrived.push(handle);
                    continue;
                }
                let pos = actor.snapshot.root.position;
                let dx = goal.target_world[0] - pos[0];
                let dy = goal.target_world[1] - pos[1];
                let dist = dx.hypot(dy);
                if dist <= goal.stop_radius_m.max(0.02) {
                    actor.snapshot.velocity = [0.0, 0.0, 0.0];
                    arrived.push(handle);
                } else {
                    let step = (goal.speed_mps * dt).min(dist);
                    let ux = dx / dist;
                    let uy = dy / dist;
                    actor.snapshot.root.position[0] += ux * step;
                    actor.snapshot.root.position[1] += uy * step;
                    actor.snapshot.velocity = [ux * goal.speed_mps, uy * goal.speed_mps, 0.0];
                }
            } else {
                arrived.push(handle);
            }
        }
        for handle in arrived {
            self.active_nav.remove(&handle);
        }

        out.clear_in_place();
        out.tick = tick;
        out.delta_sec = self.fixed_dt_sec;
        out.sim_time_sec = (tick as f64) * (self.fixed_dt_sec as f64);
        out.player_handle = self.player_handle;

        for actor in self.actors.values() {
            let start = out.bones.len() as u32;
            out.bones.extend_from_slice(&actor.bones);
            let mut snap = actor.snapshot.clone();
            snap.bone_slice = (start, actor.bones.len() as u16);
            out.actors.push(snap);
        }

        for anchor in self.anchors.values() {
            out.anchors.push(anchor.clone());
        }
        for (&dict, &(_refs, rem)) in &self.dict_streaming {
            if rem == 0 {
                out.loaded_anim_dicts.push(dict);
            }
        }
        out.witnesses.append(&mut self.pending_witnesses);

        self.last_snapshot_hash = out.content_hash();
    }

    fn execute_commands(&mut self, tick: TickId, cmds: &[StampedCommand]) -> u32 {
        let mut dropped_stale = 0u32;

        for stamped in cmds {
            match &stamped.command {
                SceneCommand::RequestAnimDict { dict } => {
                    let entry = self
                        .dict_streaming
                        .entry(*dict)
                        .or_insert((0, self.streaming_delay_ticks));
                    entry.0 += 1;
                }
                SceneCommand::ReleaseAnimDict { dict } => {
                    if let Some((refs, _)) = self.dict_streaming.get_mut(dict) {
                        *refs = refs.saturating_sub(1);
                        if *refs == 0 {
                            self.dict_streaming.remove(dict);
                        }
                    }
                }
                SceneCommand::SnapshotActorAppearance { actor, scene } => {
                    if !self.is_valid_actor(*actor) {
                        dropped_stale += 1;
                        continue;
                    }
                    self.active_appearance_snapshots.insert((*actor, *scene));
                }
                SceneCommand::RestoreActorAppearance { actor, scene } => {
                    self.active_appearance_snapshots.remove(&(*actor, *scene));
                    if !self.is_valid_actor(*actor) {
                        dropped_stale += 1;
                    }
                }
                SceneCommand::SetPairwiseNoCollision { a, b, suppress } => {
                    if !self.is_valid_actor(*a) || !self.is_valid_actor(*b) {
                        dropped_stale += 1;
                        continue;
                    }
                    let pair = Self::canonical_pair(*a, *b);
                    if *suppress {
                        self.suppressed_collisions.insert(pair);
                    } else {
                        self.suppressed_collisions.remove(&pair);
                    }
                }
                SceneCommand::SetAmbientAiLock { actor, locked } => {
                    if !self.is_valid_actor(*actor) {
                        dropped_stale += 1;
                        continue;
                    }
                    if *locked {
                        self.ai_locked_actors.insert(*actor);
                    } else {
                        self.ai_locked_actors.remove(actor);
                    }
                }
                SceneCommand::ReserveAnchor { anchor_id, scene } => {
                    if let Some(anchor) = self.anchors.get_mut(anchor_id) {
                        anchor.reserved_by = *scene;
                    } else {
                        dropped_stale += 1;
                    }
                }
                SceneCommand::NavigateToAnchor {
                    actor,
                    target_world,
                    stop_radius_m,
                    speed_mps,
                    ..
                } => {
                    if !self.is_valid_actor(*actor) {
                        dropped_stale += 1;
                        continue;
                    }
                    self.active_nav.insert(
                        *actor,
                        NavGoal {
                            target_world: *target_world,
                            stop_radius_m: *stop_radius_m,
                            speed_mps: *speed_mps,
                        },
                    );
                }
                SceneCommand::CancelNavigation { actor } => {
                    if !self.is_valid_actor(*actor) {
                        dropped_stale += 1;
                        continue;
                    }
                    self.active_nav.remove(actor);
                    if let Some(a) = self.actors.get_mut(&actor.raw) {
                        a.snapshot.velocity = [0.0, 0.0, 0.0];
                    }
                }
                SceneCommand::PlayLayeredClip { actor, .. }
                | SceneCommand::StopLayeredClip { actor, .. }
                | SceneCommand::SetTwoBoneIkPin { actor, .. }
                | SceneCommand::SetPelvisOffset { actor, .. }
                | SceneCommand::SetEuphoriaStiffness { actor, .. }
                | SceneCommand::SetGazeTarget { actor, .. }
                | SceneCommand::SetFacialExpression { actor, .. }
                | SceneCommand::SetPlaybackRate { actor, .. }
                | SceneCommand::TriggerAudioCue { actor, .. }
                | SceneCommand::SwapVariation { actor, .. } => {
                    if !self.is_valid_actor(*actor) {
                        dropped_stale += 1;
                    }
                }
                SceneCommand::TriggerNativeWitnessAlert {
                    witness, subject, ..
                } => {
                    if !self.is_valid_actor(*witness) || !self.is_valid_actor(*subject) {
                        dropped_stale += 1;
                    }
                }
                SceneCommand::SetCinematicCamera { scene, .. } => {
                    if self
                        .cleared_camera_ticks
                        .get(scene)
                        .is_some_and(|&cleared_tick| stamped.issued_tick <= cleared_tick)
                    {
                        dropped_stale += 1;
                        continue;
                    }
                    self.active_cameras.insert(*scene);
                }
                SceneCommand::ClearCinematicCamera { scene, .. } => {
                    self.active_cameras.remove(scene);
                    self.cleared_camera_ticks
                        .entry(*scene)
                        .and_modify(|prev| *prev = (*prev).max(stamped.issued_tick))
                        .or_insert(stamped.issued_tick);
                }
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    weight,
                    overrides,
                    ..
                } => {
                    if !self.is_valid_actor(*actor) {
                        dropped_stale += 1;
                        continue;
                    }
                    if *weight <= 0.0 || overrides.is_empty() {
                        self.last_pose_overrides.remove(actor);
                    } else {
                        self.pose_override_apply_count += 1;
                        self.last_pose_overrides.insert(*actor, overrides.clone());
                    }
                }
                SceneCommand::AttachProp {
                    actor,
                    scene,
                    prop_model_hash,
                    ..
                } => {
                    if !self.is_valid_actor(*actor) {
                        dropped_stale += 1;
                        continue;
                    }
                    self.active_props.insert((*actor, *scene, *prop_model_hash));
                }
                SceneCommand::DetachProp {
                    actor,
                    scene,
                    prop_model_hash,
                } => {
                    self.active_props.remove(&(*actor, *scene, *prop_model_hash));
                    if !self.is_valid_actor(*actor) {
                        dropped_stale += 1;
                    }
                }
            }
        }

        if let Some(recorder) = &mut self.recorder {
            let loaded_dicts = self
                .dict_streaming
                .iter()
                .filter_map(|(dict, (_, rem))| (*rem == 0).then_some(*dict))
                .collect();
            recorder.push(TraceFrame {
                tick,
                sim_time_sec: (tick as f64) * (self.fixed_dt_sec as f64),
                snapshot_hash: self.last_snapshot_hash,
                dropped_stale_handles: dropped_stale,
                loaded_dicts,
                commands: cmds.to_vec(),
            });
        }

        dropped_stale
    }

    fn anim_dict_status(&self, dict: AnimDictHash) -> AnimDictStatus {
        match self.dict_streaming.get(&dict) {
            None => AnimDictStatus::Unloaded,
            Some((_, 0)) => AnimDictStatus::Loaded,
            Some((_, _)) => AnimDictStatus::Loading,
        }
    }

    fn raycast_surface(
        &self,
        origin: [f32; 3],
        dir: [f32; 3],
        max_dist: f32,
        _ignore: &[EntityHandle],
    ) -> Option<SurfaceHit> {
        if dir[2] >= -1e-5 {
            return None;
        }
        let t = (self.ground_z - origin[2]) / dir[2];
        if t < 0.0 || t > max_dist {
            return None;
        }
        Some(SurfaceHit {
            position: [origin[0] + dir[0] * t, origin[1] + dir[1] * t, self.ground_z],
            normal: self.ground_normal,
            distance: t,
            hit_entity: None,
        })
    }
}
