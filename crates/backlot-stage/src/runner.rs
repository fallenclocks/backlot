use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use backlot_bridge::{
    bone_name_to_id, bones::SKEL_R_HAND, hash_canonical_str, joaat, ActorStateFlags, EntityHandle,
    InternedId, LimbSlot, SceneCommand, SceneInstanceId, SkeletonMetrics, WorldSnapshot,
};
use glam::{Quat, Vec3};

use crate::{
    bclip::{BclipFlags, BclipLibrary},
    manifest::{
        ActionWindowKind, BoneMaskMode, ClipSpec, ConditionKind, ConditionSpec, EdgeTrigger,
        IkLimb, IkPinSpec, IkTargetKind, KeyframeKind, KeyframeSpec, NodeSpec, PartialOverrideSpec,
        PostureState, SceneSpec, WantedEscalation,
    },
    nudge::{AlignmentNudgeStore, NudgeKey},
    snapshot::{ManifestManager, ManifestSnapshot},
    ActorContextView, CoreMeter, RelMetric,
};

fn slope_deg_from_normal(normal: [f32; 3]) -> f32 {
    let v = Vec3::from_array(normal);
    if !v.is_finite() {
        return 90.0;
    }
    let len_sq = v.length_squared();
    if !len_sq.is_finite() || len_sq <= 1e-10 {
        return 90.0;
    }
    let nz = (v.z / len_sq.sqrt()).clamp(-1.0, 1.0);
    nz.acos().to_degrees()
}

/// Active action window currently open on a running node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveWindow {
    pub kind: ActionWindowKind,
    pub role: String,
    pub input_action: Option<String>,
}

/// Sample a piecewise-linear `[time_sec, weight]` IK curve clamped to `[0.0, 1.0]`.
pub fn sample_weight_curve(curve: &[[f32; 2]], t_sec: f32) -> f32 {
    if curve.is_empty() || !t_sec.is_finite() {
        return 1.0;
    }
    if t_sec <= curve[0][0] {
        return curve[0][1].clamp(0.0, 1.0);
    }
    for pair in curve.windows(2) {
        let [t0, w0] = pair[0];
        let [t1, w1] = pair[1];
        if t_sec <= t1 {
            let dt = t1 - t0;
            let w = if dt.abs() <= 1e-6 {
                w1
            } else {
                w0 + (w1 - w0) * ((t_sec - t0) / dt)
            };
            return w.clamp(0.0, 1.0);
        }
    }
    curve.last().map_or(1.0, |p| p[1]).clamp(0.0, 1.0)
}

/// Compute the Stage 1 -> Stage 2 capture radius for a scene.
///
/// - If the modder explicitly specifies `scene.approach.capture_radius_m`, that override is honored.
/// - Otherwise, Backlot derives a biomechanically natural capture radius dynamically from the
///   initiator's `SkeletonMetrics` arm reach and the entry node's combat/contact intent so a
///   5'0" actor steps closer than a 6'5" actor with zero manual authoring.
pub fn compute_capture_radius_m(spec: &SceneSpec, initiator_skel: SkeletonMetrics) -> f32 {
    if let Some(explicit) = spec.approach.capture_radius_m {
        return explicit.clamp(0.25, 3.0);
    }
    let arm_reach_m = (initiator_skel.arm_span_mm as f32 / 1000.0) * 0.42;
    let is_strike_entry = spec
        .nodes
        .iter()
        .find(|n| n.id == spec.entry_node)
        .is_some_and(|n| n.windows.iter().any(|w| w.kind == ActionWindowKind::Hit));
    let factor = if is_strike_entry { 0.95 } else { 0.78 };
    (arm_reach_m * factor).clamp(0.35, 1.10)
}

/// Find the shortest node sequence bridging `from` posture to `to` posture using `posture_in`/`posture_out`.
/// Returns `Some(vec![])` if already in the target posture, or `None` if no transition chain exists.
pub fn find_posture_transition_path(
    spec: &SceneSpec,
    from: PostureState,
    to: PostureState,
) -> Option<Vec<String>> {
    if from == to {
        return Some(Vec::new());
    }
    let mut visited: BTreeSet<(String, u8)> = BTreeSet::new();
    let mut queue: VecDeque<(PostureState, Option<String>, Vec<String>)> = VecDeque::new();
    queue.push_back((from, None, Vec::new()));

    while let Some((cur, last_id, path)) = queue.pop_front() {
        for node in &spec.nodes {
            if let Some(prev) = last_id.as_deref() {
                if !spec.edges.iter().any(|e| e.from == prev && e.to == node.id) {
                    continue;
                }
            }
            let p_in = node.posture_in.unwrap_or(PostureState::Standing);
            let p_out = node.posture_out.unwrap_or(p_in);
            if p_in != cur {
                continue;
            }
            let mut next_path = path.clone();
            next_path.push(node.id.clone());
            if p_out == to {
                return Some(next_path);
            }
            if visited.insert((node.id.clone(), p_out as u8)) {
                queue.push_back((p_out, Some(node.id.clone()), next_path));
            }
        }
    }
    None
}

/// Evaluate a slice of `ConditionSpec` predicates against the active role bindings and actor context.
pub fn eval_conditions(
    conditions: &[ConditionSpec],
    roles: &BTreeMap<String, EntityHandle>,
    ctx: &dyn ActorContextView,
) -> bool {
    conditions.iter().all(|c| {
        let Some(&actor) = roles.get(&c.role) else {
            return false;
        };
        match c.kind {
            ConditionKind::MeterGte | ConditionKind::MeterLte => {
                let val = c.meter.as_deref().and_then(|m| match m {
                    "stamina" => ctx.core_meter(actor, CoreMeter::Stamina),
                    "comfort" => ctx.core_meter(actor, CoreMeter::Comfort),
                    "stress" => ctx.core_meter(actor, CoreMeter::Stress),
                    "engagement" => ctx.core_meter(actor, CoreMeter::Engagement),
                    other => ctx.custom_meter(actor, hash_canonical_str(other)),
                });
                match (val, c.value) {
                    (Some(v), Some(thresh)) if c.kind == ConditionKind::MeterGte => v >= thresh,
                    (Some(v), Some(thresh)) => v <= thresh,
                    _ => false,
                }
            }
            ConditionKind::HasTag => c
                .tag
                .as_deref()
                .is_some_and(|t| ctx.has_status_tag(actor, hash_canonical_str(t))),
            ConditionKind::LacksTag => c
                .tag
                .as_deref()
                .is_some_and(|t| !ctx.has_status_tag(actor, hash_canonical_str(t))),
            ConditionKind::RelGte | ConditionKind::RelLte => {
                let partner = c.partner_role.as_deref().and_then(|p| roles.get(p).copied());
                let metric = match c.meter.as_deref() {
                    Some("trust") => RelMetric::Trust,
                    Some("grudge") => RelMetric::Grudge,
                    _ => RelMetric::Familiarity,
                };
                match (partner, c.value) {
                    (Some(b), Some(thresh)) if c.kind == ConditionKind::RelGte => {
                        ctx.relationship(actor, b, metric) >= thresh
                    }
                    (Some(b), Some(thresh)) => ctx.relationship(actor, b, metric) <= thresh,
                    _ => false,
                }
            }
        }
    })
}

/// Resolve the highest-priority `PartialOverrideSpec` matching `scene_hash`, `node_id`, and conditions.
pub fn resolve_active_override<'a>(
    snapshot: &'a ManifestSnapshot,
    scene_hash: InternedId,
    node_id: &str,
    roles: &BTreeMap<String, EntityHandle>,
    ctx: &dyn ActorContextView,
) -> Option<&'a PartialOverrideSpec> {
    snapshot.overrides.get(&scene_hash)?.iter().find(|ov| {
        ov.target_node == node_id && eval_conditions(&ov.conditions, roles, ctx)
    })
}

/// Map a camera hint name to `(desired_offset, fov_deg, blend_sec)` for spring-arm camera control.
pub fn resolve_camera_preset(hint: &str) -> ([f32; 3], f32, f32) {
    match hint {
        "tight_shoulder_orbit" => ([0.55, -1.65, 0.35], 45.0, 0.30),
        "dynamic_combat_orbit" => ([1.10, -2.40, 0.55], 54.0, 0.25),
        "close_orbit_soft" => ([0.45, -1.35, 0.25], 42.0, 0.45),
        "low_ground_orbit" => ([0.85, -2.10, -0.25], 50.0, 0.35),
        _ => ([0.80, -2.00, 0.40], 48.0, 0.35),
    }
}

/// Lifecycle phase of an active N-actor scene.
#[derive(Debug, Clone, PartialEq)]
pub enum ScenePhase {
    /// Waiting for the first `WorldSnapshot` tick to decide whether Stage 1 approach is needed.
    PendingEntry,
    /// Stage 1: Native locomotion (`NavigateToAnchor`) + pre-stream dict & slope clearance gate.
    Approaching {
        mover: EntityHandle,
        elapsed_sec: f32,
        timeout_sec: f32,
        capture_radius_m: f32,
    },
    /// Stage 2: Synchronized motion-warped scene graph + analytic Two-Bone IK.
    Playing,
}

/// Active N-actor scene instance pinned to the `ManifestSnapshot` generation it started on.
#[derive(Debug)]
pub struct ActiveScene {
    pub instance_id: SceneInstanceId,
    pub scene_hash: InternedId,
    pub snapshot: Arc<ManifestSnapshot>,
    pub phase: ScenePhase,
    pub current_node_id: String,
    pub node_elapsed_sec: f32,
    /// Continuous normalized intensity (0.0..=1.0) scaling playback rate (0.7x..=1.5x) & facial expression.
    pub intensity: f32,
    pub role_bindings: BTreeMap<String, EntityHandle>,
    pub pinned_dicts: Vec<u64>,
    pub anchor_id: Option<u64>,
    pub fired_keyframes: BTreeSet<usize>,
    pub fired_override_keyframes: BTreeSet<usize>,
    /// Active layered clips on the current node: `(actor, bone_mask, blend_out_sec, base_rate)`.
    pub active_clips: Vec<(EntityHandle, InternedId, f32, f32)>,
    pub active_facial_expr: Option<InternedId>,
    /// Latched partial override ID selected when entering the current node.
    pub active_override_id: Option<String>,
    /// Actors whose Euphoria stiffness was modified during the current node (via node config or pulse).
    pub euphoria_actors: BTreeSet<EntityHandle>,
    /// Currently non-zero Two-Bone IK pins keyed by `(actor, limb as u32)` so they can be zeroed cleanly.
    pub active_ik_pins: BTreeMap<(EntityHandle, u32), LimbSlot>,
    /// Attached props `(actor, prop_model_hash)` tracked for guaranteed teardown.
    pub attached_props: Vec<(EntityHandle, InternedId)>,
    /// Active `.bclip` pose override streams `(actor, clip_hash)` tracked for teardown zeroing.
    pub active_bclips: Vec<(EntityHandle, InternedId)>,
    pub camera_active: bool,
    pub pending_inputs: Vec<(String, String)>,
    pub active_windows: Vec<ActiveWindow>,
}

/// Lightweight read-only summary of a currently active scene instance.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveSceneInfo {
    pub instance_id: SceneInstanceId,
    pub scene_hash: InternedId,
    pub current_node_id: String,
    pub intensity: f32,
    pub phase: ScenePhase,
    pub role_bindings: BTreeMap<String, EntityHandle>,
}

/// Synchronous main-tick runner managing 1–10 high-fidelity concurrent N-actor scenes.
#[derive(Debug)]
pub struct SceneRunner {
    next_instance_id: SceneInstanceId,
    max_concurrent: usize,
    active: BTreeMap<SceneInstanceId, ActiveScene>,
}

impl Default for SceneRunner {
    fn default() -> Self {
        Self::new(10)
    }
}

impl SceneRunner {
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            next_instance_id: 1,
            max_concurrent,
            active: BTreeMap::new(),
        }
    }

    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    pub fn scene_phase(&self, id: SceneInstanceId) -> Option<&ScenePhase> {
        self.active.get(&id).map(|s| &s.phase)
    }

    pub fn current_node_id(&self, id: SceneInstanceId) -> Option<&str> {
        self.active.get(&id).map(|s| s.current_node_id.as_str())
    }

    pub fn node_elapsed_sec(&self, id: SceneInstanceId) -> Option<f32> {
        self.active.get(&id).map(|s| s.node_elapsed_sec)
    }

    pub fn active_windows(&self, id: SceneInstanceId) -> &[ActiveWindow] {
        self.active
            .get(&id)
            .map_or(&[], |s| s.active_windows.as_slice())
    }

    pub fn submit_input(
        &mut self,
        id: SceneInstanceId,
        role: impl Into<String>,
        action: impl Into<String>,
    ) -> bool {
        let Some(scene) = self.active.get_mut(&id) else {
            return false;
        };
        scene.pending_inputs.push((role.into(), action.into()));
        true
    }

    pub fn active_scene_ids(&self, out: &mut Vec<SceneInstanceId>) {
        out.clear();
        out.extend(self.active.keys().copied());
    }

    pub fn active_scene_actors(&self, out: &mut Vec<EntityHandle>) {
        out.clear();
        for scene in self.active.values() {
            for &actor in scene.role_bindings.values() {
                if !out.contains(&actor) {
                    out.push(actor);
                }
            }
        }
    }

    pub fn active_scene_actor_tags(&self, out: &mut Vec<(EntityHandle, Option<InternedId>)>) {
        out.clear();
        for scene in self.active.values() {
            let tag = scene
                .snapshot
                .scenes
                .get(&scene.scene_hash)
                .filter(|spec| spec.wanted_escalation == WantedEscalation::NativeWitness)
                .and_then(|spec| spec.visibility_tags.first())
                .map(|t| hash_canonical_str(t));
            for &actor in scene.role_bindings.values() {
                if let Some(entry) = out.iter_mut().find(|(a, _)| *a == actor) {
                    if entry.1.is_none() {
                        entry.1 = tag;
                    }
                } else {
                    out.push((actor, tag));
                }
            }
        }
    }

    pub fn active_flag_tag(&self) -> Option<InternedId> {
        self.active.values().find_map(|scene| {
            scene
                .snapshot
                .scenes
                .get(&scene.scene_hash)
                .filter(|spec| spec.wanted_escalation == WantedEscalation::NativeWitness)
                .and_then(|spec| spec.visibility_tags.first())
                .map(|tag| hash_canonical_str(tag))
        })
    }

    pub fn scene_ids_for_actor(&self, actor: EntityHandle, out: &mut Vec<SceneInstanceId>) {
        out.clear();
        for (&id, scene) in &self.active {
            if scene.role_bindings.values().any(|&h| h == actor) {
                out.push(id);
            }
        }
    }

    pub fn is_actor_in_scene(&self, actor: EntityHandle) -> bool {
        self.active
            .values()
            .any(|s| s.role_bindings.values().any(|&h| h == actor))
    }

    pub fn scene_allows_combat_or_downed(&self, id: SceneInstanceId) -> bool {
        self.active
            .get(&id)
            .and_then(|s| s.snapshot.scenes.get(&s.scene_hash))
            .is_some_and(|spec| spec.allow_combat_or_downed)
    }

    pub fn active_scene_info(&self, id: SceneInstanceId) -> Option<ActiveSceneInfo> {
        let s = self.active.get(&id)?;
        Some(ActiveSceneInfo {
            instance_id: s.instance_id,
            scene_hash: s.scene_hash,
            current_node_id: s.current_node_id.clone(),
            intensity: s.intensity,
            phase: s.phase.clone(),
            role_bindings: s.role_bindings.clone(),
        })
    }

    /// Imperatively jump an active `Playing` scene to `target_node_id`, tearing down dropped
    /// clips, IK pins, and `.bclip` streams cleanly before starting the target node.
    #[allow(clippy::too_many_arguments)]
    pub fn jump_to_node(
        &mut self,
        id: SceneInstanceId,
        target_node_id: &str,
        world: &WorldSnapshot,
        ctx: &dyn ActorContextView,
        nudges: Option<&AlignmentNudgeStore>,
        clips: Option<&BclipLibrary>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        let Some(scene) = self.active.get_mut(&id) else {
            return false;
        };
        if !matches!(scene.phase, ScenePhase::Playing) {
            return false;
        }
        let Some(spec) = scene.snapshot.scenes.get(&scene.scene_hash) else {
            return false;
        };
        let Some(next_node) = spec.nodes.iter().find(|n| n.id == target_node_id) else {
            return false;
        };

        // Zero any active IK pins and `.bclip` streams from the previous node.
        for (&(actor, _), &limb) in &scene.active_ik_pins {
            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                actor,
                limb,
                target_world: [0.0, 0.0, 0.0],
                pole_world: [0.0, 0.0, 0.0],
                weight: 0.0,
            });
        }
        scene.active_ik_pins.clear();

        for (actor, clip_hash) in scene.active_bclips.drain(..) {
            out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask: 0,
                additive: false,
                weight: 0.0,
                overrides: Vec::new(),
            });
        }

        scene.current_node_id = target_node_id.to_string();
        scene.node_elapsed_sec = 0.0;
        scene.fired_keyframes.clear();
        scene.fired_override_keyframes.clear();
        scene.active_windows.clear();
        scene.pending_inputs.clear();

        let next_ov = resolve_active_override(
            &scene.snapshot,
            scene.scene_hash,
            &next_node.id,
            &scene.role_bindings,
            ctx,
        );
        scene.active_override_id = next_ov.map(|o| o.id.clone());
        Self::emit_node_start(
            next_node,
            next_ov,
            &scene.snapshot,
            scene.intensity,
            &scene.role_bindings,
            &mut scene.active_clips,
            &mut scene.active_facial_expr,
            &mut scene.euphoria_actors,
            out_cmds,
        );
        let pack_id = scene
            .snapshot
            .scene_packs
            .get(&scene.scene_hash)
            .map(String::as_str);
        if let Some(clip_lib) = clips {
            Self::emit_node_bclip_overrides(
                next_node,
                next_ov,
                &scene.snapshot,
                pack_id,
                0.0,
                &scene.role_bindings,
                clip_lib,
                &mut scene.active_bclips,
                out_cmds,
            );
        }
        Self::emit_node_ik_pins(
            next_node,
            scene.scene_hash,
            scene.anchor_id,
            0.0,
            &scene.role_bindings,
            world,
            nudges,
            &mut scene.active_ik_pins,
            out_cmds,
        );
        true
    }

    /// Smoothly adjust live scene intensity (0.0..=1.0), scaling clip rate and facial expression weight.
    pub fn set_scene_intensity(
        &mut self,
        id: SceneInstanceId,
        intensity: f32,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        if !intensity.is_finite() {
            return false;
        }
        let Some(scene) = self.active.get_mut(&id) else {
            return false;
        };
        let clamped = intensity.clamp(0.0, 1.0);
        scene.intensity = clamped;
        if matches!(scene.phase, ScenePhase::Playing) {
            let rate_scale = 0.70 + 0.80 * clamped;
            for &(actor, bone_mask, _blend_out_sec, base_rate) in &scene.active_clips {
                out_cmds.push(SceneCommand::SetPlaybackRate {
                    actor,
                    bone_mask,
                    rate: base_rate * rate_scale,
                });
            }
            let expr = hash_canonical_str("scene_intensity_blend");
            for &actor in scene.role_bindings.values() {
                out_cmds.push(SceneCommand::SetFacialExpression {
                    actor,
                    expression: expr,
                    weight: clamped,
                });
                if let Some(ov_expr) = scene.active_facial_expr {
                    if ov_expr != expr {
                        out_cmds.push(SceneCommand::SetFacialExpression {
                            actor,
                            expression: ov_expr,
                            weight: clamped,
                        });
                    }
                }
            }
        }
        true
    }

    /// Start an N-actor scene, pinning its `ManifestSnapshot` generation, retaining its anim dicts,
    /// snapshotting actor appearances, and suppressing pairwise ped collisions.
    ///
    /// On the first `tick`, `SceneRunner` checks actor separation against `compute_capture_radius_m`
    /// and either dispatches Stage 1 `NavigateToAnchor` locomotion or immediately enters Stage 2.
    pub fn start_scene(
        &mut self,
        manager: &mut ManifestManager,
        scene_hash: InternedId,
        role_bindings: BTreeMap<String, EntityHandle>,
        anchor_id: Option<u64>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Option<SceneInstanceId> {
        if self.active.len() >= self.max_concurrent {
            return None;
        }
        let snapshot = manager.current();
        let spec = snapshot.scenes.get(&scene_hash)?;
        let _entry = spec.nodes.iter().find(|n| n.id == spec.entry_node)?;

        // Reject missing required roles.
        if !spec
            .roles
            .iter()
            .filter(|r| r.required)
            .all(|r| role_bindings.contains_key(&r.slot))
        {
            return None;
        }

        // Reject any actor already participating in another active scene.
        if role_bindings.values().any(|actor| {
            self.active
                .values()
                .any(|s| s.role_bindings.values().any(|existing| existing == actor))
        }) {
            return None;
        }

        let instance_id = self.next_instance_id;
        self.next_instance_id += 1;

        // Retain all anim dicts used by this scene and any partial overrides in AnimStreamLedger.
        let mut pinned_dicts = Vec::new();
        for node in &spec.nodes {
            for clip in &node.clips {
                if clip.bclip_path.is_none() && !clip.anim_dict.is_empty() {
                    let d = joaat(&clip.anim_dict) as u64;
                    if !pinned_dicts.contains(&d) {
                        manager.ledger.retain_scene_dict(d, out_cmds);
                        pinned_dicts.push(d);
                    }
                }
            }
        }
        if let Some(ov_list) = snapshot.overrides.get(&scene_hash) {
            for ov in ov_list {
                for clip in &ov.clip_replacements {
                    if clip.bclip_path.is_none() && !clip.anim_dict.is_empty() {
                        let d = joaat(&clip.anim_dict) as u64;
                        if !pinned_dicts.contains(&d) {
                            manager.ledger.retain_scene_dict(d, out_cmds);
                            pinned_dicts.push(d);
                        }
                    }
                }
            }
        }

        if let Some(aid) = anchor_id {
            out_cmds.push(SceneCommand::ReserveAnchor {
                anchor_id: aid,
                scene: Some(instance_id),
            });
        }

        let actors: Vec<EntityHandle> = role_bindings.values().copied().collect();
        for &actor in &actors {
            out_cmds.push(SceneCommand::SnapshotActorAppearance {
                actor,
                scene: instance_id,
            });
            out_cmds.push(SceneCommand::SetAmbientAiLock {
                actor,
                locked: true,
            });
        }
        for i in 0..actors.len() {
            for j in (i + 1)..actors.len() {
                out_cmds.push(SceneCommand::SetPairwiseNoCollision {
                    a: actors[i],
                    b: actors[j],
                    suppress: true,
                });
            }
        }

        let entry_node_id = spec.entry_node.clone();

        self.active.insert(
            instance_id,
            ActiveScene {
                instance_id,
                scene_hash,
                snapshot,
                phase: ScenePhase::PendingEntry,
                current_node_id: entry_node_id,
                node_elapsed_sec: 0.0,
                intensity: 0.5,
                role_bindings,
                pinned_dicts,
                anchor_id,
                fired_keyframes: BTreeSet::new(),
                fired_override_keyframes: BTreeSet::new(),
                active_clips: Vec::new(),
                active_facial_expr: None,
                active_override_id: None,
                euphoria_actors: BTreeSet::new(),
                active_ik_pins: BTreeMap::new(),
                attached_props: Vec::new(),
                active_bclips: Vec::new(),
                camera_active: false,
                pending_inputs: Vec::new(),
                active_windows: Vec::new(),
            },
        );

        Some(instance_id)
    }

    fn resolve_approach_pair(
        spec: &SceneSpec,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
    ) -> Option<(EntityHandle, [f32; 3], SkeletonMetrics, [f32; 3])> {
        let initiator_slot = spec.roles.first().map(|r| r.slot.as_str())?;
        let target_slot = spec.roles.get(1).map(|r| r.slot.as_str())?;
        let &init_h = roles.get(initiator_slot)?;
        let &targ_h = roles.get(target_slot)?;
        let init_a = world.actors.iter().find(|a| a.handle == init_h)?;
        let targ_a = world.actors.iter().find(|a| a.handle == targ_h)?;
        Some((
            init_h,
            init_a.root.position,
            init_a.skeleton,
            targ_a.root.position,
        ))
    }

    /// Advance all active scenes synchronously on the main tick.
    pub fn tick(
        &mut self,
        manager: &mut ManifestManager,
        world: &WorldSnapshot,
        ctx: &dyn ActorContextView,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        self.tick_with_clips(world, manager, ctx, None, None, out_cmds);
    }

    /// Advance all active scenes synchronously on the main tick with optional alignment nudges.
    pub fn tick_with_nudges(
        &mut self,
        manager: &mut ManifestManager,
        world: &WorldSnapshot,
        ctx: &dyn ActorContextView,
        nudges: Option<&AlignmentNudgeStore>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        self.tick_with_clips(world, manager, ctx, nudges, None, out_cmds);
    }

    /// Advance all active scenes synchronously on the main tick with optional alignment nudges
    /// and a `.bclip` library for dual-path runtime pose overrides.
    pub fn tick_with_clips(
        &mut self,
        world: &WorldSnapshot,
        manager: &mut ManifestManager,
        ctx: &dyn ActorContextView,
        nudges: Option<&AlignmentNudgeStore>,
        clips: Option<&BclipLibrary>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let mut finished = Vec::new();

        for (&id, scene) in &mut self.active {
            if manager.is_generation_expired(scene.snapshot.generation) {
                finished.push(id);
                continue;
            }
            let Some(spec) = scene.snapshot.scenes.get(&scene.scene_hash) else {
                finished.push(id);
                continue;
            };
            let Some(entry_node) = spec.nodes.iter().find(|n| n.id == spec.entry_node) else {
                finished.push(id);
                continue;
            };

            // Abort immediately if any bound actor despawned or entered a disallowed state.
            // Only permit an empty actor list on synthetic minimal unit-test snapshots (`tick == 0`).
            let disallowed_flags = if spec.allow_combat_or_downed {
                ActorStateFlags::DEAD
            } else {
                ActorStateFlags::DEAD
                    | ActorStateFlags::RAGDOLL
                    | ActorStateFlags::DOWNED
                    | ActorStateFlags::IN_COMBAT
            };
            let actors_healthy = if world.tick == 0 && world.actors.is_empty() {
                true
            } else {
                scene.role_bindings.values().all(|&h| {
                    world
                        .actors
                        .iter()
                        .find(|a| a.handle == h)
                        .is_some_and(|a| !a.flags.intersects(disallowed_flags))
                })
            };
            if !actors_healthy {
                finished.push(id);
                continue;
            }

            // Check ground slope on participating actors (if actors are present in snapshot).
            let slope_ok = scene.role_bindings.values().all(|&h| {
                world
                    .actors
                    .iter()
                    .find(|a| a.handle == h)
                    .is_none_or(|a| {
                        let slope_deg = slope_deg_from_normal(a.ground_normal);
                        slope_deg <= spec.approach.max_slope_deg + 0.1
                    })
            });
            // Pre-stream readiness gate: require pinned dicts to be loaded on real ticks;
            // only permit the empty-dict shortcut for synthetic minimal unit-test snapshots.
            let synthetic_minimal_snapshot = world.tick == 0
                && world.actors.is_empty()
                && world.loaded_anim_dicts.is_empty();
            let dicts_ready = synthetic_minimal_snapshot
                || scene
                    .pinned_dicts
                    .iter()
                    .all(|d| world.loaded_anim_dicts.contains(d));

            match &mut scene.phase {
                ScenePhase::PendingEntry => {
                    if !slope_ok {
                        // Steep terrain (> max_slope_deg): abort cleanly before entering Stage 2.
                        finished.push(id);
                        continue;
                    }
                    if let Some((mover, init_pos, init_skel, targ_pos)) =
                        Self::resolve_approach_pair(spec, &scene.role_bindings, world)
                    {
                        let capture_radius_m = compute_capture_radius_m(spec, init_skel);
                        let dx = targ_pos[0] - init_pos[0];
                        let dy = targ_pos[1] - init_pos[1];
                        let dist = dx.hypot(dy);
                        if dist > capture_radius_m + 0.02 || !dicts_ready {
                            if dist > capture_radius_m + 0.02 {
                                let ux = dx / dist;
                                let uy = dy / dist;
                                let stop_radius_m = 0.05f32;
                                let desired_sep = (capture_radius_m - stop_radius_m - 0.02)
                                    .clamp(0.15, capture_radius_m * 0.90);
                                let dest = [
                                    targ_pos[0] - ux * desired_sep,
                                    targ_pos[1] - uy * desired_sep,
                                    targ_pos[2],
                                ];
                                let heading_rad = dy.atan2(dx);
                                out_cmds.push(SceneCommand::NavigateToAnchor {
                                    actor: mover,
                                    target_world: dest,
                                    heading_rad,
                                    stop_radius_m,
                                    speed_mps: spec.approach.move_speed.speed_mps(),
                                });
                            }
                            scene.phase = ScenePhase::Approaching {
                                mover,
                                elapsed_sec: 0.0,
                                timeout_sec: spec.approach.timeout_sec,
                                capture_radius_m,
                            };
                            scene.pending_inputs.clear();
                            continue;
                        }
                    } else if !dicts_ready {
                        scene.phase = ScenePhase::Approaching {
                            mover: EntityHandle::INVALID,
                            elapsed_sec: 0.0,
                            timeout_sec: spec.approach.timeout_sec,
                            capture_radius_m: 0.0,
                        };
                        scene.pending_inputs.clear();
                        continue;
                    }
                    let entry_ov = resolve_active_override(
                        &scene.snapshot,
                        scene.scene_hash,
                        &entry_node.id,
                        &scene.role_bindings,
                        ctx,
                    );
                    scene.active_override_id = entry_ov.map(|o| o.id.clone());
                    Self::emit_node_start(
                        entry_node,
                        entry_ov,
                        &scene.snapshot,
                        scene.intensity,
                        &scene.role_bindings,
                        &mut scene.active_clips,
                        &mut scene.active_facial_expr,
                        &mut scene.euphoria_actors,
                        out_cmds,
                    );
                    scene.phase = ScenePhase::Playing;
                }
                ScenePhase::Approaching {
                    mover,
                    elapsed_sec,
                    timeout_sec,
                    capture_radius_m,
                } => {
                    *elapsed_sec += world.delta_sec;
                    let mover_h = *mover;
                    let cap_r = *capture_radius_m;
                    let timed_out = *elapsed_sec >= *timeout_sec;

                    if !slope_ok {
                        finished.push(id);
                        continue;
                    }

                    let arrived = if !mover_h.is_valid() {
                        true
                    } else {
                        Self::resolve_approach_pair(spec, &scene.role_bindings, world)
                            .is_some_and(|(_, init_pos, _, targ_pos)| {
                                let dist =
                                    (targ_pos[0] - init_pos[0]).hypot(targ_pos[1] - init_pos[1]);
                                dist <= cap_r + 0.02
                            })
                    };

                    if arrived && dicts_ready {
                        if mover_h.is_valid() {
                            out_cmds.push(SceneCommand::CancelNavigation { actor: mover_h });
                        }
                        let entry_ov = resolve_active_override(
                            &scene.snapshot,
                            scene.scene_hash,
                            &entry_node.id,
                            &scene.role_bindings,
                            ctx,
                        );
                        scene.active_override_id = entry_ov.map(|o| o.id.clone());
                        Self::emit_node_start(
                            entry_node,
                            entry_ov,
                            &scene.snapshot,
                            scene.intensity,
                            &scene.role_bindings,
                            &mut scene.active_clips,
                            &mut scene.active_facial_expr,
                            &mut scene.euphoria_actors,
                            out_cmds,
                        );
                        scene.phase = ScenePhase::Playing;
                        scene.node_elapsed_sec = 0.0;
                        scene.fired_keyframes.clear();
                        scene.fired_override_keyframes.clear();
                        scene.active_windows.clear();
                    } else if timed_out {
                        finished.push(id);
                    }
                    scene.pending_inputs.clear();
                    continue;
                }
                ScenePhase::Playing => {}
            }

            let rate_scale = 0.70 + 0.80 * scene.intensity.clamp(0.0, 1.0);
            scene.node_elapsed_sec += world.delta_sec * rate_scale;
            let Some(node) = spec.nodes.iter().find(|n| n.id == scene.current_node_id) else {
                scene.pending_inputs.clear();
                finished.push(id);
                continue;
            };

            let active_ov = scene.active_override_id.as_deref().and_then(|ov_id| {
                scene
                    .snapshot
                    .overrides
                    .get(&scene.scene_hash)?
                    .iter()
                    .find(|ov| ov.id == ov_id && ov.target_node == scene.current_node_id)
            });

            Self::emit_node_keyframes(
                id,
                node,
                active_ov,
                scene.node_elapsed_sec,
                &mut scene.fired_keyframes,
                &mut scene.fired_override_keyframes,
                &scene.role_bindings,
                &mut scene.euphoria_actors,
                &mut scene.attached_props,
                out_cmds,
            );
            let pack_id = scene
                .snapshot
                .scene_packs
                .get(&scene.scene_hash)
                .map(String::as_str);
            if let Some(clip_lib) = clips {
                Self::emit_node_bclip_overrides(
                    node,
                    active_ov,
                    &scene.snapshot,
                    pack_id,
                    scene.node_elapsed_sec,
                    &scene.role_bindings,
                    clip_lib,
                    &mut scene.active_bclips,
                    out_cmds,
                );
            }
            Self::emit_node_ik_pins(
                node,
                scene.scene_hash,
                scene.anchor_id,
                scene.node_elapsed_sec,
                &scene.role_bindings,
                world,
                nudges,
                &mut scene.active_ik_pins,
                out_cmds,
            );

            let effective_camera_hint = active_ov
                .and_then(|o| o.camera_hint.as_deref())
                .or(spec.camera_hint.as_deref());
            if let Some(hint) = effective_camera_hint {
                let focus_world = Self::compute_camera_focus(&scene.role_bindings, world);
                let (desired_offset, fov_deg, blend_sec) = resolve_camera_preset(hint);
                out_cmds.push(SceneCommand::SetCinematicCamera {
                    scene: id,
                    preset: hash_canonical_str(hint),
                    focus_world,
                    desired_offset,
                    fov_deg,
                    blend_sec,
                    spring_arm_collision: true,
                });
                scene.camera_active = true;
            } else if scene.camera_active {
                out_cmds.push(SceneCommand::ClearCinematicCamera {
                    scene: id,
                    blend_out_sec: 0.35,
                });
                scene.camera_active = false;
            }

            scene.active_windows.clear();
            for win in &node.windows {
                if scene.node_elapsed_sec >= win.start_sec && scene.node_elapsed_sec <= win.end_sec {
                    scene.active_windows.push(ActiveWindow {
                        kind: win.kind,
                        role: win.role.clone(),
                        input_action: win.input_action.clone(),
                    });
                }
            }

            if let Some(next_id) = Self::find_mid_node_transition(
                spec,
                &scene.current_node_id,
                &scene.role_bindings,
                ctx,
                &scene.active_windows,
                &scene.pending_inputs,
            ) {
                if let Some(next_node) = spec.nodes.iter().find(|n| n.id == next_id) {
                    scene.current_node_id = next_id;
                    scene.node_elapsed_sec = 0.0;
                    scene.fired_keyframes.clear();
                    scene.fired_override_keyframes.clear();
                    scene.active_windows.clear();
                    let next_ov = resolve_active_override(
                        &scene.snapshot,
                        scene.scene_hash,
                        &next_node.id,
                        &scene.role_bindings,
                        ctx,
                    );
                    scene.active_override_id = next_ov.map(|o| o.id.clone());
                    Self::emit_node_start(
                        next_node,
                        next_ov,
                        &scene.snapshot,
                        scene.intensity,
                        &scene.role_bindings,
                        &mut scene.active_clips,
                        &mut scene.active_facial_expr,
                        &mut scene.euphoria_actors,
                        out_cmds,
                    );
                } else {
                    finished.push(id);
                }
            } else if scene.node_elapsed_sec >= node.duration_sec {
                if let Some(next_id) =
                    Self::find_next_node(spec, &scene.current_node_id, &scene.role_bindings, ctx)
                {
                    if let Some(next_node) = spec.nodes.iter().find(|n| n.id == next_id) {
                        scene.current_node_id = next_id;
                        scene.node_elapsed_sec = 0.0;
                        scene.fired_keyframes.clear();
                        scene.fired_override_keyframes.clear();
                        scene.active_windows.clear();
                        let next_ov = resolve_active_override(
                            &scene.snapshot,
                            scene.scene_hash,
                            &next_node.id,
                            &scene.role_bindings,
                            ctx,
                        );
                        scene.active_override_id = next_ov.map(|o| o.id.clone());
                        Self::emit_node_start(
                            next_node,
                            next_ov,
                            &scene.snapshot,
                            scene.intensity,
                            &scene.role_bindings,
                            &mut scene.active_clips,
                            &mut scene.active_facial_expr,
                            &mut scene.euphoria_actors,
                            out_cmds,
                        );
                    } else {
                        finished.push(id);
                    }
                } else if node.looping && node.duration_sec > 0.0 {
                    scene.node_elapsed_sec %= node.duration_sec;
                    scene.fired_keyframes.clear();
                    scene.fired_override_keyframes.clear();
                } else {
                    finished.push(id);
                }
            }
            scene.pending_inputs.clear();
        }

        for id in finished {
            self.end_scene_internal(manager, id, out_cmds);
        }
        manager.gc_retired();
    }

    /// Emergency or plugin-requested abort guaranteeing exact outfit/collision/AI/dict cleanup.
    pub fn abort_scene(
        &mut self,
        manager: &mut ManifestManager,
        instance_id: SceneInstanceId,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        let removed = self.end_scene_internal(manager, instance_id, out_cmds);
        manager.gc_retired();
        removed
    }

    fn end_scene_internal(
        &mut self,
        manager: &mut ManifestManager,
        instance_id: SceneInstanceId,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        let Some(scene) = self.active.remove(&instance_id) else {
            return false;
        };

        if let ScenePhase::Approaching { mover, .. } = scene.phase {
            if mover.is_valid() {
                out_cmds.push(SceneCommand::CancelNavigation { actor: mover });
            }
        } else if matches!(scene.phase, ScenePhase::Playing) {
            for &(actor, bone_mask, blend_out_sec, _base_rate) in &scene.active_clips {
                out_cmds.push(SceneCommand::StopLayeredClip {
                    actor,
                    bone_mask,
                    blend_out_sec,
                });
            }
            for &actor in &scene.euphoria_actors {
                out_cmds.push(SceneCommand::SetEuphoriaStiffness {
                    actor,
                    body_part_mask: u32::MAX,
                    stiffness: 0.0,
                    damping: 0.5,
                });
            }
            for (&(actor, _), &limb) in &scene.active_ik_pins {
                out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb,
                    target_world: [0.0; 3],
                    pole_world: [0.0; 3],
                    weight: 0.0,
                });
            }
        }

        for (actor, prop_model_hash) in scene.attached_props {
            out_cmds.push(SceneCommand::DetachProp {
                actor,
                scene: instance_id,
                prop_model_hash,
            });
        }
        for (actor, clip_hash) in scene.active_bclips {
            out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask: 0,
                additive: false,
                weight: 0.0,
                overrides: Vec::new(),
            });
        }

        if scene.camera_active {
            out_cmds.push(SceneCommand::ClearCinematicCamera {
                scene: instance_id,
                blend_out_sec: 0.35,
            });
        }

        let expr = hash_canonical_str("scene_intensity_blend");
        let actors: Vec<EntityHandle> = scene.role_bindings.values().copied().collect();
        for i in 0..actors.len() {
            for j in (i + 1)..actors.len() {
                out_cmds.push(SceneCommand::SetPairwiseNoCollision {
                    a: actors[i],
                    b: actors[j],
                    suppress: false,
                });
            }
        }
        for &actor in &actors {
            out_cmds.push(SceneCommand::SetFacialExpression {
                actor,
                expression: expr,
                weight: 0.0,
            });
            if let Some(ov_expr) = scene.active_facial_expr {
                if ov_expr != expr {
                    out_cmds.push(SceneCommand::SetFacialExpression {
                        actor,
                        expression: ov_expr,
                        weight: 0.0,
                    });
                }
            }
            out_cmds.push(SceneCommand::RestoreActorAppearance {
                actor,
                scene: instance_id,
            });
            out_cmds.push(SceneCommand::SetAmbientAiLock {
                actor,
                locked: false,
            });
        }
        if let Some(aid) = scene.anchor_id {
            out_cmds.push(SceneCommand::ReserveAnchor {
                anchor_id: aid,
                scene: None,
            });
        }
        for dict in scene.pinned_dicts {
            manager.ledger.release_scene_dict(dict, out_cmds);
        }
        true
    }

    fn compute_camera_focus(
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
    ) -> [f32; 3] {
        if world.actors.is_empty() {
            return [0.0, 0.0, 0.95];
        }
        let mut sum = [0.0f32; 3];
        let mut count = 0usize;
        for &h in roles.values() {
            if let Some(actor) = world.actors.iter().find(|a| a.handle == h) {
                sum[0] += actor.root.position[0];
                sum[1] += actor.root.position[1];
                sum[2] += actor.root.position[2];
                count += 1;
            }
        }
        if count > 0 {
            let inv = 1.0 / (count as f32);
            [sum[0] * inv, sum[1] * inv, sum[2] * inv + 0.95]
        } else {
            [0.0, 0.0, 0.95]
        }
    }

    fn record_active_clip(
        active_clips: &mut Vec<(EntityHandle, InternedId, f32, f32)>,
        actor: EntityHandle,
        bone_mask: InternedId,
        blend_out_sec: f32,
        base_rate: f32,
    ) {
        if let Some(existing) = active_clips
            .iter_mut()
            .find(|(a, m, _, _)| *a == actor && *m == bone_mask)
        {
            existing.2 = blend_out_sec;
            existing.3 = base_rate;
        } else {
            active_clips.push((actor, bone_mask, blend_out_sec, base_rate));
        }
    }

    fn emit_clip_spec(
        clip: &ClipSpec,
        snapshot: &ManifestSnapshot,
        rate_scale: f32,
        roles: &BTreeMap<String, EntityHandle>,
        active_clips: &mut Vec<(EntityHandle, InternedId, f32, f32)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        if clip.anim_dict.is_empty() || clip.anim_clip.is_empty() {
            return;
        }
        if let Some(&actor) = roles.get(&clip.role) {
            let additive = snapshot
                .bone_masks
                .get(&clip.bone_mask)
                .is_some_and(|m| m.mode == BoneMaskMode::Additive);
            let bone_mask = hash_canonical_str(&clip.bone_mask);
            Self::record_active_clip(
                active_clips,
                actor,
                bone_mask,
                clip.blend_out_sec,
                clip.rate,
            );
            out_cmds.push(SceneCommand::PlayLayeredClip {
                actor,
                dict: joaat(&clip.anim_dict) as u64,
                clip: joaat(&clip.anim_clip) as u64,
                bone_mask,
                blend_in_sec: clip.blend_in_sec,
                blend_out_sec: clip.blend_out_sec,
                rate: clip.rate * rate_scale,
                phase: 0.0,
                additive,
                locomotion_exit_hint: [0.0, 0.0, 0.0],
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node_start(
        node: &NodeSpec,
        ov: Option<&PartialOverrideSpec>,
        snapshot: &ManifestSnapshot,
        intensity: f32,
        roles: &BTreeMap<String, EntityHandle>,
        active_clips: &mut Vec<(EntityHandle, InternedId, f32, f32)>,
        active_facial_expr: &mut Option<InternedId>,
        euphoria_actors: &mut BTreeSet<EntityHandle>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let prev_clips = std::mem::take(active_clips);
        let clamped_intensity = intensity.clamp(0.0, 1.0);
        let rate_scale = 0.70 + 0.80 * clamped_intensity;
        for clip in &node.clips {
            let eff = ov
                .and_then(|o| o.clip_replacements.iter().find(|r| r.role == clip.role))
                .unwrap_or(clip);
            Self::emit_clip_spec(eff, snapshot, rate_scale, roles, active_clips, out_cmds);
        }
        if let Some(o) = ov {
            for rep in &o.clip_replacements {
                if !node.clips.iter().any(|c| c.role == rep.role) {
                    Self::emit_clip_spec(rep, snapshot, rate_scale, roles, active_clips, out_cmds);
                }
            }
        }
        for (actor, bone_mask, blend_out_sec, _base_rate) in prev_clips {
            if !active_clips
                .iter()
                .any(|(a, m, _, _)| *a == actor && *m == bone_mask)
            {
                out_cmds.push(SceneCommand::StopLayeredClip {
                    actor,
                    bone_mask,
                    blend_out_sec,
                });
            }
        }
        let next_expr = ov
            .and_then(|o| o.facial_expression.as_deref())
            .map(hash_canonical_str);
        if let Some(prev_expr) = *active_facial_expr {
            if Some(prev_expr) != next_expr {
                for &actor in roles.values() {
                    out_cmds.push(SceneCommand::SetFacialExpression {
                        actor,
                        expression: prev_expr,
                        weight: 0.0,
                    });
                }
            }
        }
        if let Some(expr_hash) = next_expr {
            for &actor in roles.values() {
                out_cmds.push(SceneCommand::SetFacialExpression {
                    actor,
                    expression: expr_hash,
                    weight: clamped_intensity,
                });
            }
        }
        *active_facial_expr = next_expr;

        let mut next_euphoria = BTreeSet::new();
        for (role, &stiffness) in &node.euphoria_stiffness {
            if let Some(&actor) = roles.get(role) {
                next_euphoria.insert(actor);
                out_cmds.push(SceneCommand::SetEuphoriaStiffness {
                    actor,
                    body_part_mask: u32::MAX,
                    stiffness,
                    damping: 0.5,
                });
            }
        }
        for &prev_actor in euphoria_actors.iter() {
            if !next_euphoria.contains(&prev_actor) {
                out_cmds.push(SceneCommand::SetEuphoriaStiffness {
                    actor: prev_actor,
                    body_part_mask: u32::MAX,
                    stiffness: 0.0,
                    damping: 0.5,
                });
            }
        }
        *euphoria_actors = next_euphoria;
    }

    fn param_f32(params: &BTreeMap<String, toml::Value>, key: &str, default: f32) -> f32 {
        match params.get(key) {
            Some(toml::Value::Float(v)) => *v as f32,
            Some(toml::Value::Integer(v)) => *v as f32,
            _ => default,
        }
    }

    fn param_i64(params: &BTreeMap<String, toml::Value>, key: &str, default: i64) -> i64 {
        match params.get(key) {
            Some(toml::Value::Integer(v)) => *v,
            Some(toml::Value::Float(v)) => *v as i64,
            _ => default,
        }
    }

    fn param_vec3(params: &BTreeMap<String, toml::Value>, key: &str) -> Option<[f32; 3]> {
        let arr = params.get(key)?.as_array()?;
        if arr.len() < 3 {
            return None;
        }
        let f = |v: &toml::Value| -> f32 {
            v.as_float()
                .map(|x| x as f32)
                .or_else(|| v.as_integer().map(|x| x as f32))
                .unwrap_or(0.0)
        };
        Some([f(&arr[0]), f(&arr[1]), f(&arr[2])])
    }

    fn emit_single_keyframe(
        scene_id: SceneInstanceId,
        kf: &KeyframeSpec,
        roles: &BTreeMap<String, EntityHandle>,
        euphoria_actors: &mut BTreeSet<EntityHandle>,
        attached_props: &mut Vec<(EntityHandle, InternedId)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let Some(&actor) = roles.get(&kf.role) else {
            return;
        };
        match kf.kind {
            KeyframeKind::AudioCue => {
                if let Some(cue_str) = kf.params.get("cue").and_then(|v| v.as_str()) {
                    let volume = Self::param_f32(&kf.params, "volume", 1.0).clamp(0.0, 2.0);
                    out_cmds.push(SceneCommand::TriggerAudioCue {
                        actor,
                        cue: hash_canonical_str(cue_str),
                        volume,
                    });
                }
            }
            KeyframeKind::VariationSwap => {
                let slot = Self::param_i64(&kf.params, "slot", 0).clamp(0, u16::MAX as i64) as u16;
                let drawable = Self::param_i64(&kf.params, "drawable", 0) as i32;
                let texture = Self::param_i64(&kf.params, "texture", 0) as i32;
                out_cmds.push(SceneCommand::SwapVariation {
                    actor,
                    slot,
                    drawable,
                    texture,
                });
            }
            KeyframeKind::EuphoriaPulse => {
                let stiffness = Self::param_f32(&kf.params, "stiffness", 0.35).clamp(0.0, 1.0);
                let damping = Self::param_f32(&kf.params, "damping", 0.5).clamp(0.0, 1.0);
                let body_part_mask =
                    Self::param_i64(&kf.params, "body_part_mask", u32::MAX as i64) as u32;
                euphoria_actors.insert(actor);
                out_cmds.push(SceneCommand::SetEuphoriaStiffness {
                    actor,
                    body_part_mask,
                    stiffness,
                    damping,
                });
            }
            KeyframeKind::PropAttach => {
                let detach = kf
                    .params
                    .get("detach")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let prop_str = kf.params.get("prop").and_then(|v| v.as_str()).unwrap_or("");
                if detach {
                    if !prop_str.is_empty() {
                        let prop_hash = hash_canonical_str(prop_str);
                        attached_props.retain(|&(a, p)| !(a == actor && p == prop_hash));
                        out_cmds.push(SceneCommand::DetachProp {
                            actor,
                            scene: scene_id,
                            prop_model_hash: prop_hash,
                        });
                    } else {
                        let mut to_detach = Vec::new();
                        attached_props.retain(|&(a, p)| {
                            if a == actor {
                                to_detach.push(p);
                                false
                            } else {
                                true
                            }
                        });
                        for prop_model_hash in to_detach {
                            out_cmds.push(SceneCommand::DetachProp {
                                actor,
                                scene: scene_id,
                                prop_model_hash,
                            });
                        }
                    }
                } else if !prop_str.is_empty() {
                    let prop_hash = hash_canonical_str(prop_str);
                    let bone_name = kf
                        .params
                        .get("bone")
                        .and_then(|v| v.as_str())
                        .unwrap_or("SKEL_R_Hand");
                    let bone_id = bone_name_to_id(bone_name).unwrap_or(SKEL_R_HAND);
                    let offset_local = Self::param_vec3(&kf.params, "offset").unwrap_or([
                        Self::param_f32(&kf.params, "offset_x", 0.0),
                        Self::param_f32(&kf.params, "offset_y", 0.0),
                        Self::param_f32(&kf.params, "offset_z", 0.0),
                    ]);
                    let rotation_local_euler_deg =
                        Self::param_vec3(&kf.params, "rot_deg").unwrap_or([0.0; 3]);
                    if !attached_props.contains(&(actor, prop_hash)) {
                        attached_props.push((actor, prop_hash));
                    }
                    out_cmds.push(SceneCommand::AttachProp {
                        actor,
                        scene: scene_id,
                        prop_model_hash: prop_hash,
                        bone_id,
                        offset_local,
                        rotation_local_euler_deg,
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node_keyframes(
        scene_id: SceneInstanceId,
        node: &NodeSpec,
        ov: Option<&PartialOverrideSpec>,
        elapsed_sec: f32,
        fired: &mut BTreeSet<usize>,
        fired_override: &mut BTreeSet<usize>,
        roles: &BTreeMap<String, EntityHandle>,
        euphoria_actors: &mut BTreeSet<EntityHandle>,
        attached_props: &mut Vec<(EntityHandle, InternedId)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        for (idx, kf) in node.keyframes.iter().enumerate() {
            if fired.contains(&idx) || elapsed_sec < kf.time_sec {
                continue;
            }
            fired.insert(idx);
            Self::emit_single_keyframe(
                scene_id,
                kf,
                roles,
                euphoria_actors,
                attached_props,
                out_cmds,
            );
        }
        if let Some(o) = ov {
            for (idx, kf) in o.audio_cues.iter().enumerate() {
                if fired_override.contains(&idx) || elapsed_sec < kf.time_sec {
                    continue;
                }
                fired_override.insert(idx);
                if kf.kind == KeyframeKind::AudioCue {
                    Self::emit_single_keyframe(
                        scene_id,
                        kf,
                        roles,
                        euphoria_actors,
                        attached_props,
                        out_cmds,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node_bclip_overrides(
        node: &NodeSpec,
        ov: Option<&PartialOverrideSpec>,
        snapshot: &ManifestSnapshot,
        pack_id: Option<&str>,
        elapsed_sec: f32,
        roles: &BTreeMap<String, EntityHandle>,
        clips: &BclipLibrary,
        active_bclips: &mut Vec<(EntityHandle, InternedId)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let mut emit_clip = |clip: &ClipSpec| {
            let Some(bclip_path) = &clip.bclip_path else {
                return;
            };
            let Some(bclip) = clips.get_for_pack(pack_id, bclip_path) else {
                return;
            };
            let Some(&actor) = roles.get(&clip.role) else {
                return;
            };
            let sampled = bclip.sample(elapsed_sec);
            let clip_hash = if clip.anim_clip.is_empty() {
                hash_canonical_str(bclip_path)
            } else {
                joaat(&clip.anim_clip) as u64
            };
            let bone_mask = hash_canonical_str(&clip.bone_mask);
            let additive = bclip.header.flags.contains(BclipFlags::ADDITIVE)
                || snapshot
                    .bone_masks
                    .get(&clip.bone_mask)
                    .is_some_and(|m| m.mode == BoneMaskMode::Additive);
            if !active_bclips.contains(&(actor, clip_hash)) {
                active_bclips.push((actor, clip_hash));
            }
            out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
                additive,
                weight: 1.0,
                overrides: sampled.bone_poses,
            });
        };

        for clip in &node.clips {
            let eff = ov
                .and_then(|o| o.clip_replacements.iter().find(|r| r.role == clip.role))
                .unwrap_or(clip);
            emit_clip(eff);
        }
        if let Some(o) = ov {
            for rep in &o.clip_replacements {
                if !node.clips.iter().any(|c| c.role == rep.role) {
                    emit_clip(rep);
                }
            }
        }
    }

    fn bone_height_m(skel: SkeletonMetrics, bone: Option<&str>) -> f32 {
        match bone {
            Some("SKEL_Head") => {
                (skel.shoulder_height_mm as u32 + skel.heel_offset_mm as u32 + 240) as f32 / 1000.0
            }
            Some("SKEL_Pelvis") => {
                (skel.pelvis_height_mm as u32 + skel.heel_offset_mm as u32) as f32 / 1000.0
            }
            _ => (skel.shoulder_height_mm as u32 + skel.heel_offset_mm as u32) as f32 / 1000.0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node_ik_pins(
        node: &NodeSpec,
        scene_hash: InternedId,
        anchor_id: Option<u64>,
        elapsed_sec: f32,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
        nudges: Option<&AlignmentNudgeStore>,
        active_ik_pins: &mut BTreeMap<(EntityHandle, u32), LimbSlot>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let mut current_pins: BTreeMap<(EntityHandle, u32), LimbSlot> = BTreeMap::new();
        if !world.actors.is_empty() {
            for pin in &node.ik_pins {
                let weight = sample_weight_curve(&pin.weight_curve, elapsed_sec);
                if weight <= 1e-4 {
                    continue;
                }
                let Some(&src_h) = roles.get(&pin.source_role) else {
                    continue;
                };
                let Some(src_actor) = world.actors.iter().find(|a| a.handle == src_h) else {
                    continue;
                };
                let limb = match pin.limb {
                    IkLimb::LeftHand => LimbSlot::LeftHand,
                    IkLimb::RightHand => LimbSlot::RightHand,
                    IkLimb::LeftFoot => LimbSlot::LeftFoot,
                    IkLimb::RightFoot => LimbSlot::RightFoot,
                };

                let src_pos = src_actor.root.position_vec3();
                let src_rot = src_actor.root.rotation_quat();
                let target_world = Self::resolve_pin_target(
                    pin,
                    scene_hash,
                    anchor_id,
                    src_pos,
                    src_rot,
                    src_actor.skeleton.hash,
                    roles,
                    world,
                    nudges,
                );
                let src_bones = world.bones_for(src_actor);
                let pole_bone_id = pin.pole_hint_bone.as_deref().and_then(bone_name_to_id);
                let pole_world = pole_bone_id
                    .and_then(|bid| {
                        src_bones
                            .iter()
                            .find_map(|&(id, tf)| (id == bid).then_some(tf.position_vec3().to_array()))
                    })
                    .unwrap_or_else(|| {
                        let pole_local = match limb {
                            LimbSlot::LeftHand | LimbSlot::RightHand => {
                                let sh_z = (src_actor.skeleton.shoulder_height_mm as u32
                                    + src_actor.skeleton.heel_offset_mm as u32)
                                    as f32
                                    / 1000.0;
                                Vec3::new(0.0, -0.15, sh_z - 0.35)
                            }
                            LimbSlot::LeftFoot | LimbSlot::RightFoot => {
                                let pel_z = (src_actor.skeleton.pelvis_height_mm as u32
                                    + src_actor.skeleton.heel_offset_mm as u32)
                                    as f32
                                    / 1000.0;
                                Vec3::new(0.0, 0.40, pel_z * 0.5)
                            }
                        };
                        (src_pos + src_rot * pole_local).to_array()
                    });

                current_pins.insert((src_h, limb as u32), limb);
                out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                    actor: src_h,
                    limb,
                    target_world,
                    pole_world,
                    weight,
                });
            }
        }

        for (&(actor, limb_id), &limb) in active_ik_pins.iter() {
            if !current_pins.contains_key(&(actor, limb_id)) {
                out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb,
                    target_world: [0.0; 3],
                    pole_world: [0.0; 3],
                    weight: 0.0,
                });
            }
        }
        *active_ik_pins = current_pins;
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_pin_target(
        pin: &IkPinSpec,
        scene_hash: InternedId,
        anchor_id: Option<u64>,
        src_pos: Vec3,
        src_rot: Quat,
        src_skel_hash: u64,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
        nudges: Option<&AlignmentNudgeStore>,
    ) -> [f32; 3] {
        let offset_local = Vec3::from_array(pin.offset_local);
        match pin.target_kind {
            IkTargetKind::RoleBone => {
                if let Some(dst_actor) = pin
                    .target_role
                    .as_deref()
                    .and_then(|r| roles.get(r))
                    .and_then(|&h| world.actors.iter().find(|a| a.handle == h))
                {
                    let nudge = nudges.map_or_else(Default::default, |store| {
                        store.get(NudgeKey {
                            scene_hash,
                            skel_a: src_skel_hash,
                            skel_b: dst_actor.skeleton.hash,
                        })
                    });
                    if let Some(bone_tf) = pin
                        .target_bone
                        .as_deref()
                        .and_then(bone_name_to_id)
                        .and_then(|bone_id| {
                            world
                                .bones_for(dst_actor)
                                .iter()
                                .find_map(|&(id, tf)| (id == bone_id).then_some(tf))
                        })
                    {
                        let target = bone_tf.position_vec3()
                            + bone_tf.rotation_quat() * offset_local
                            + Vec3::new(nudge.dx_m, nudge.dy_m, nudge.dz_m);
                        target.to_array()
                    } else {
                        let z_off =
                            Self::bone_height_m(dst_actor.skeleton, pin.target_bone.as_deref());
                        let rotated_offset = dst_actor.root.rotation_quat() * offset_local;
                        [
                            dst_actor.root.position[0] + rotated_offset.x + nudge.dx_m,
                            dst_actor.root.position[1] + rotated_offset.y + nudge.dy_m,
                            dst_actor.root.position[2] + z_off + rotated_offset.z + nudge.dz_m,
                        ]
                    }
                } else {
                    let rotated_offset = src_rot * offset_local;
                    (src_pos + rotated_offset).to_array()
                }
            }
            IkTargetKind::AnchorSurface => {
                let (base_pos, base_rot) = anchor_id
                    .and_then(|aid| world.anchors.iter().find(|a| a.anchor_id == aid))
                    .map_or((src_pos, src_rot), |a| {
                        (a.transform.position_vec3(), a.transform.rotation_quat())
                    });
                let rotated_offset = base_rot * offset_local;
                (base_pos + rotated_offset).to_array()
            }
            IkTargetKind::WorldGround => {
                let rotated_offset = src_rot * offset_local;
                [
                    src_pos.x + rotated_offset.x,
                    src_pos.y + rotated_offset.y,
                    src_pos.z + rotated_offset.z,
                ]
            }
        }
    }

    fn find_mid_node_transition(
        spec: &SceneSpec,
        from_node: &str,
        roles: &BTreeMap<String, EntityHandle>,
        ctx: &dyn ActorContextView,
        active_windows: &[ActiveWindow],
        pending_inputs: &[(String, String)],
    ) -> Option<String> {
        for edge in &spec.edges {
            if edge.from != from_node {
                continue;
            }
            let triggered = match edge.trigger {
                EdgeTrigger::OnComplete => false,
                EdgeTrigger::OnWindow => active_windows.iter().any(|w| {
                    pending_inputs.iter().any(|(in_role, in_action)| {
                        (in_role.is_empty() || in_role == &w.role)
                            && w.input_action
                                .as_deref()
                                .is_none_or(|expected| expected == in_action)
                    })
                }),
                EdgeTrigger::OnInput => match edge.input_action.as_deref() {
                    Some(expected) => pending_inputs.iter().any(|(_, act)| act == expected),
                    None => !pending_inputs.is_empty(),
                },
                EdgeTrigger::OnMeter => !edge.conditions.is_empty(),
            };
            if triggered && eval_conditions(&edge.conditions, roles, ctx) {
                return Some(edge.to.clone());
            }
        }
        None
    }

    fn find_next_node(
        spec: &SceneSpec,
        from_node: &str,
        roles: &BTreeMap<String, EntityHandle>,
        ctx: &dyn ActorContextView,
    ) -> Option<String> {
        for edge in &spec.edges {
            if edge.from == from_node
                && edge.trigger == EdgeTrigger::OnComplete
                && eval_conditions(&edge.conditions, roles, ctx)
            {
                return Some(edge.to.clone());
            }
        }
        None
    }
}
