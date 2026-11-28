use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use backlot_bridge::{
    hash_canonical_str, joaat, ActorStateFlags, EntityHandle, InternedId, LimbSlot, SceneCommand,
    SceneInstanceId, SkeletonMetrics, WorldSnapshot,
};

use crate::{
    manifest::{
        ActionWindowKind, BoneMaskMode, ClipSpec, ConditionKind, ConditionSpec, EdgeTrigger,
        IkLimb, IkPinSpec, IkTargetKind, KeyframeKind, KeyframeSpec, NodeSpec, PartialOverrideSpec,
        PostureState, SceneSpec,
    },
    nudge::{AlignmentNudgeStore, NudgeKey},
    snapshot::{ManifestManager, ManifestSnapshot},
    ActorContextView, CoreMeter, RelMetric,
};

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
    pub active_clips: Vec<(EntityHandle, InternedId, f32)>,
    pub active_facial_expr: Option<InternedId>,
    pub camera_active: bool,
    pub pending_inputs: Vec<(String, String)>,
    pub active_windows: Vec<ActiveWindow>,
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

    pub fn active_flag_tag(&self) -> Option<InternedId> {
        self.active.values().find_map(|scene| {
            scene
                .snapshot
                .scenes
                .get(&scene.scene_hash)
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

    /// Smoothly adjust live scene intensity (0.0..=1.0), scaling clip rate and facial expression weight.
    pub fn set_scene_intensity(
        &mut self,
        id: SceneInstanceId,
        intensity: f32,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        let Some(scene) = self.active.get_mut(&id) else {
            return false;
        };
        let clamped = intensity.clamp(0.0, 1.0);
        scene.intensity = clamped;
        let rate = 0.70 + 0.80 * clamped;
        if let Some(spec) = scene.snapshot.scenes.get(&scene.scene_hash) {
            if let Some(node) = spec.nodes.iter().find(|n| n.id == scene.current_node_id) {
                for clip in &node.clips {
                    if let Some(&actor) = scene.role_bindings.get(&clip.role) {
                        out_cmds.push(SceneCommand::SetPlaybackRate {
                            actor,
                            bone_mask: hash_canonical_str(&clip.bone_mask),
                            rate: clip.rate * rate,
                        });
                    }
                }
            }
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

        let instance_id = self.next_instance_id;
        self.next_instance_id += 1;

        // Retain all anim dicts used by this scene and any partial overrides in AnimStreamLedger.
        let mut pinned_dicts = Vec::new();
        for node in &spec.nodes {
            for clip in &node.clips {
                let d = joaat(&clip.anim_dict) as u64;
                if !pinned_dicts.contains(&d) {
                    manager.ledger.retain_scene_dict(d, out_cmds);
                    pinned_dicts.push(d);
                }
            }
        }
        if let Some(ov_list) = snapshot.overrides.get(&scene_hash) {
            for ov in ov_list {
                for clip in &ov.clip_replacements {
                    let d = joaat(&clip.anim_dict) as u64;
                    if !pinned_dicts.contains(&d) {
                        manager.ledger.retain_scene_dict(d, out_cmds);
                        pinned_dicts.push(d);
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
        self.tick_with_nudges(manager, world, ctx, None, out_cmds);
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
        let mut finished = Vec::new();

        for (&id, scene) in &mut self.active {
            let Some(spec) = scene.snapshot.scenes.get(&scene.scene_hash) else {
                finished.push(id);
                continue;
            };
            let Some(entry_node) = spec.nodes.iter().find(|n| n.id == spec.entry_node) else {
                finished.push(id);
                continue;
            };

            // Abort immediately if any bound actor despawned or entered combat/ragdoll/downed/dead.
            let actors_healthy = if world.actors.is_empty() {
                true
            } else {
                scene.role_bindings.values().all(|&h| {
                    world.actors.iter().find(|a| a.handle == h).is_some_and(|a| {
                        !a.flags.intersects(
                            ActorStateFlags::DEAD
                                | ActorStateFlags::RAGDOLL
                                | ActorStateFlags::DOWNED
                                | ActorStateFlags::IN_COMBAT,
                        )
                    })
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
                        let slope_deg = a.ground_normal[2].clamp(-1.0, 1.0).acos().to_degrees();
                        slope_deg <= spec.approach.max_slope_deg + 0.1
                    })
            });
            // Pre-stream readiness gate: when the bridge reports loaded_anim_dicts, verify pinned dicts are ready.
            let dicts_ready = world.loaded_anim_dicts.is_empty()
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
                            continue;
                        }
                    }
                    let entry_ov = resolve_active_override(
                        &scene.snapshot,
                        scene.scene_hash,
                        &entry_node.id,
                        &scene.role_bindings,
                        ctx,
                    );
                    Self::emit_node_start(
                        entry_node,
                        entry_ov,
                        &scene.snapshot,
                        scene.intensity,
                        &scene.role_bindings,
                        &mut scene.active_clips,
                        &mut scene.active_facial_expr,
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

                    let arrived = Self::resolve_approach_pair(spec, &scene.role_bindings, world)
                        .is_some_and(|(_, init_pos, _, targ_pos)| {
                            let dist = (targ_pos[0] - init_pos[0]).hypot(targ_pos[1] - init_pos[1]);
                            dist <= cap_r + 0.02
                        });

                    if arrived && dicts_ready {
                        out_cmds.push(SceneCommand::CancelNavigation { actor: mover_h });
                        let entry_ov = resolve_active_override(
                            &scene.snapshot,
                            scene.scene_hash,
                            &entry_node.id,
                            &scene.role_bindings,
                            ctx,
                        );
                        Self::emit_node_start(
                            entry_node,
                            entry_ov,
                            &scene.snapshot,
                            scene.intensity,
                            &scene.role_bindings,
                            &mut scene.active_clips,
                            &mut scene.active_facial_expr,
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

            let active_ov = resolve_active_override(
                &scene.snapshot,
                scene.scene_hash,
                &scene.current_node_id,
                &scene.role_bindings,
                ctx,
            );

            Self::emit_node_keyframes(
                node,
                active_ov,
                scene.node_elapsed_sec,
                &mut scene.fired_keyframes,
                &mut scene.fired_override_keyframes,
                &scene.role_bindings,
                out_cmds,
            );
            Self::emit_node_ik_pins(
                node,
                scene.scene_hash,
                scene.anchor_id,
                scene.node_elapsed_sec,
                &scene.role_bindings,
                world,
                nudges,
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
                    Self::emit_node_start(
                        next_node,
                        next_ov,
                        &scene.snapshot,
                        scene.intensity,
                        &scene.role_bindings,
                        &mut scene.active_clips,
                        &mut scene.active_facial_expr,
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
                        Self::emit_node_start(
                            next_node,
                            next_ov,
                            &scene.snapshot,
                            scene.intensity,
                            &scene.role_bindings,
                            &mut scene.active_clips,
                            &mut scene.active_facial_expr,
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
            out_cmds.push(SceneCommand::CancelNavigation { actor: mover });
        } else if matches!(scene.phase, ScenePhase::Playing) {
            for &(actor, bone_mask, blend_out_sec) in &scene.active_clips {
                out_cmds.push(SceneCommand::StopLayeredClip {
                    actor,
                    bone_mask,
                    blend_out_sec,
                });
            }
            if let Some(spec) = scene.snapshot.scenes.get(&scene.scene_hash) {
                if let Some(node) = spec.nodes.iter().find(|n| n.id == scene.current_node_id) {
                    for role in node.euphoria_stiffness.keys() {
                        if let Some(&actor) = scene.role_bindings.get(role) {
                            out_cmds.push(SceneCommand::SetEuphoriaStiffness {
                                actor,
                                body_part_mask: u32::MAX,
                                stiffness: 0.0,
                                damping: 0.5,
                            });
                        }
                    }
                }
            }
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
        active_clips: &mut Vec<(EntityHandle, InternedId, f32)>,
        actor: EntityHandle,
        bone_mask: InternedId,
        blend_out_sec: f32,
    ) {
        if let Some(existing) = active_clips
            .iter_mut()
            .find(|(a, m, _)| *a == actor && *m == bone_mask)
        {
            existing.2 = blend_out_sec;
        } else {
            active_clips.push((actor, bone_mask, blend_out_sec));
        }
    }

    fn emit_clip_spec(
        clip: &ClipSpec,
        snapshot: &ManifestSnapshot,
        rate_scale: f32,
        roles: &BTreeMap<String, EntityHandle>,
        active_clips: &mut Vec<(EntityHandle, InternedId, f32)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        if let Some(&actor) = roles.get(&clip.role) {
            let additive = snapshot
                .bone_masks
                .get(&clip.bone_mask)
                .is_some_and(|m| m.mode == BoneMaskMode::Additive);
            let bone_mask = hash_canonical_str(&clip.bone_mask);
            Self::record_active_clip(active_clips, actor, bone_mask, clip.blend_out_sec);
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
        active_clips: &mut Vec<(EntityHandle, InternedId, f32)>,
        active_facial_expr: &mut Option<InternedId>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        active_clips.clear();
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

        for (role, &stiffness) in &node.euphoria_stiffness {
            if let Some(&actor) = roles.get(role) {
                out_cmds.push(SceneCommand::SetEuphoriaStiffness {
                    actor,
                    body_part_mask: u32::MAX,
                    stiffness,
                    damping: 0.5,
                });
            }
        }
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

    fn emit_single_keyframe(
        kf: &KeyframeSpec,
        roles: &BTreeMap<String, EntityHandle>,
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
                out_cmds.push(SceneCommand::SetEuphoriaStiffness {
                    actor,
                    body_part_mask,
                    stiffness,
                    damping,
                });
            }
            KeyframeKind::PropAttach => {}
        }
    }

    fn emit_node_keyframes(
        node: &NodeSpec,
        ov: Option<&PartialOverrideSpec>,
        elapsed_sec: f32,
        fired: &mut BTreeSet<usize>,
        fired_override: &mut BTreeSet<usize>,
        roles: &BTreeMap<String, EntityHandle>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        for (idx, kf) in node.keyframes.iter().enumerate() {
            if fired.contains(&idx) || elapsed_sec < kf.time_sec {
                continue;
            }
            fired.insert(idx);
            Self::emit_single_keyframe(kf, roles, out_cmds);
        }
        if let Some(o) = ov {
            for (idx, kf) in o.audio_cues.iter().enumerate() {
                if fired_override.contains(&idx) || elapsed_sec < kf.time_sec {
                    continue;
                }
                fired_override.insert(idx);
                if kf.kind == KeyframeKind::AudioCue {
                    Self::emit_single_keyframe(kf, roles, out_cmds);
                }
            }
        }
    }

    fn bone_height_m(skel: SkeletonMetrics, bone: Option<&str>) -> f32 {
        match bone {
            Some("SKEL_Head") => (skel.shoulder_height_mm + skel.heel_offset_mm + 240) as f32 / 1000.0,
            Some("SKEL_Pelvis") => (skel.pelvis_height_mm + skel.heel_offset_mm) as f32 / 1000.0,
            _ => (skel.shoulder_height_mm + skel.heel_offset_mm) as f32 / 1000.0,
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
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        if node.ik_pins.is_empty() || world.actors.is_empty() {
            return;
        }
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

            let target_world = Self::resolve_pin_target(
                pin,
                scene_hash,
                anchor_id,
                src_actor.root.position,
                src_actor.skeleton.hash,
                roles,
                world,
                nudges,
            );
            let src_pos = src_actor.root.position;
            let pole_world = match limb {
                LimbSlot::LeftHand | LimbSlot::RightHand => {
                    let sh_z = (src_actor.skeleton.shoulder_height_mm + src_actor.skeleton.heel_offset_mm)
                        as f32
                        / 1000.0;
                    [src_pos[0], src_pos[1] - 0.15, src_pos[2] + sh_z - 0.35]
                }
                LimbSlot::LeftFoot | LimbSlot::RightFoot => {
                    let pel_z = (src_actor.skeleton.pelvis_height_mm + src_actor.skeleton.heel_offset_mm)
                        as f32
                        / 1000.0;
                    [src_pos[0], src_pos[1] + 0.40, src_pos[2] + pel_z * 0.5]
                }
            };

            out_cmds.push(SceneCommand::SetTwoBoneIkPin {
                actor: src_h,
                limb,
                target_world,
                pole_world,
                weight,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_pin_target(
        pin: &IkPinSpec,
        scene_hash: InternedId,
        anchor_id: Option<u64>,
        src_pos: [f32; 3],
        src_skel_hash: u64,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
        nudges: Option<&AlignmentNudgeStore>,
    ) -> [f32; 3] {
        match pin.target_kind {
            IkTargetKind::RoleBone => {
                if let Some(dst_actor) = pin
                    .target_role
                    .as_deref()
                    .and_then(|r| roles.get(r))
                    .and_then(|&h| world.actors.iter().find(|a| a.handle == h))
                {
                    let z_off = Self::bone_height_m(dst_actor.skeleton, pin.target_bone.as_deref());
                    let nudge = nudges.map_or_else(Default::default, |store| {
                        store.get(NudgeKey {
                            scene_hash,
                            skel_a: src_skel_hash,
                            skel_b: dst_actor.skeleton.hash,
                        })
                    });
                    [
                        dst_actor.root.position[0] + pin.offset_local[0] + nudge.dx_m,
                        dst_actor.root.position[1] + pin.offset_local[1] + nudge.dy_m,
                        dst_actor.root.position[2] + z_off + pin.offset_local[2] + nudge.dz_m,
                    ]
                } else {
                    [
                        src_pos[0] + pin.offset_local[0],
                        src_pos[1] + pin.offset_local[1],
                        src_pos[2] + pin.offset_local[2],
                    ]
                }
            }
            IkTargetKind::AnchorSurface => {
                let base = anchor_id
                    .and_then(|aid| world.anchors.iter().find(|a| a.anchor_id == aid))
                    .map_or(src_pos, |a| a.transform.position);
                [
                    base[0] + pin.offset_local[0],
                    base[1] + pin.offset_local[1],
                    base[2] + pin.offset_local[2],
                ]
            }
            IkTargetKind::WorldGround => [
                src_pos[0] + pin.offset_local[0],
                src_pos[1] + pin.offset_local[1],
                pin.offset_local[2],
            ],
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
                EdgeTrigger::OnInput => !pending_inputs.is_empty(),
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
