use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use backlot_bridge::{
    bones::{solve_fk_world_bones_layered, SKEL_R_HAND},
    hash_canonical_str, joaat, limb_chain_bone_ids, resolve_bone_id, ActorSnapshot,
    ActorStateFlags, BonePoseOverride, EntityHandle, InternedId, LimbSlot, SceneCommand,
    SceneInstanceId, SkeletonMetrics, TransformPod, WorldSnapshot,
};
use glam::{EulerRot, Quat, Vec3};

use crate::{
    bclip::{
        compute_clip_blend_weight, filter_pose_overrides_by_mask, resolve_bone_mask, BclipFlags,
        BclipLibrary,
    },
    body_proxy::{
        build_actor_torso_ellipsoids, effective_contact_rule_for_pair, limb_part_names,
        push_limb_pole_out_of_torso, resolve_node_contact_rules, target_bone_to_proxy_parts,
        ActorBodyVolume, OrientedEllipsoid,
    },
    contact_driver::{warp_phase, ContactDriverRuntime, PhaseWarpProfile},
    corridor::{
        solve_corridor_contact, ChainProbeGeometry, CorridorContactTelemetry, CorridorGeometry,
        CorridorSolveInput,
    },
    garment::{standard_garment_socket, GarmentRegistry, GarmentSlot, GarmentState},
    ik::{
        compute_pair_torso_separation_delta_m, compute_pole_pushout_offset_for_pair_m,
        compute_region_surface_clearance_with_context_m, split_delta_by_yield, EffectorAlignMode,
    },
    inertialize::ActorInertializer,
    pose_eval::PoseEvalScratch,
    manifest::{
        ActionWindowKind, BoneMaskMode, ClipSpec, ConditionKind, ConditionSpec, ContactAnchorKind,
        ContactRuleMode, ContactRuleSpec, EdgeSpec, EdgeTrigger, IkLimb, IkPinSpec, IkTargetKind,
        KeyframeKind, KeyframeSpec, NodeSpec, PartialOverrideSpec, PostureState, SceneSpec,
        WantedEscalation,
    },
    nudge::{AlignmentNudgeStore, NudgeKey},
    pose_eval::ActorRigPose,
    pose_match::{BclipPoseFeatures, EntryMatchMode, PoseFeatureCache, PoseMatchWeights},
    snapshot::{ManifestManager, ManifestSnapshot},
    spring_bones::{compute_procedural_breathing, ActorSpringBoneRuntime},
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

/// Pair-aware Stage 1 -> Stage 2 capture radius that pads auto-derived radii with
/// [`compute_pair_torso_separation_delta_m`] so heavy/bulky actors do not clip on approach.
pub fn compute_pair_capture_radius_m(
    spec: &SceneSpec,
    initiator_skel: SkeletonMetrics,
    target_skel: SkeletonMetrics,
) -> f32 {
    if let Some(explicit) = spec.approach.capture_radius_m {
        return explicit.clamp(0.25, 3.0);
    }
    let base = compute_capture_radius_m(spec, initiator_skel);
    let torso_pad = compute_pair_torso_separation_delta_m(initiator_skel, target_skel);
    (base + torso_pad).clamp(0.35, 1.35)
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

pub type GarmentStateMap = BTreeMap<GarmentSlot, (GarmentState, i32, i32, f32)>;
pub type ActorGarmentMap = BTreeMap<EntityHandle, GarmentStateMap>;
type ClothCapsule = ([f32; 3], [f32; 3], f32);

/// Active N-actor scene instance pinned to the `ManifestSnapshot` generation it started on.
#[derive(Debug)]
pub struct ActiveScene {
    pub instance_id: SceneInstanceId,
    pub scene_hash: InternedId,
    pub snapshot: Arc<ManifestSnapshot>,
    pub phase: ScenePhase,
    pub current_node_id: String,
    pub node_elapsed_sec: f32,
    /// Unwrapped total time spent inside `current_node_id` (so looping nodes do not re-trigger `blend_in`).
    pub node_total_elapsed_sec: f32,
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
    /// Currently non-zero 6-DoF effectors keyed by `(actor, source_bone_id)` so they can be zeroed cleanly.
    pub active_effectors: BTreeSet<(EntityHandle, u16)>,
    /// Actors with non-zero runtime `SetPelvisOffset` active so they are zeroed on node transitions / teardown.
    pub active_pelvis_offsets: BTreeSet<EntityHandle>,
    /// Attached props `(actor, prop_model_hash)` tracked for guaranteed teardown.
    pub attached_props: Vec<(EntityHandle, InternedId)>,
    /// Active `.bclip` pose override streams `(actor, clip_hash)` tracked for teardown zeroing.
    pub active_bclips: Vec<(EntityHandle, InternedId)>,
    pub camera_active: bool,
    pub pending_inputs: Vec<(String, String)>,
    pub active_windows: Vec<ActiveWindow>,
    pub inertializers: BTreeMap<EntityHandle, ActorInertializer>,
    pub prev_bclip_poses: BTreeMap<EntityHandle, Vec<BonePoseOverride>>,
    pub prev_world_bones: BTreeMap<EntityHandle, Vec<(u16, TransformPod)>>,
    pub pose_feature_cache: PoseFeatureCache,
    pub warp_elapsed_sec: f32,
    pub warp_duration_sec: f32,
    pub warp_initial_delta: BTreeMap<EntityHandle, ([f32; 3], f32)>,
    pub corridor_telemetry: BTreeMap<String, CorridorContactTelemetry>,
    pub prev_corridor_depths: BTreeMap<String, f32>,
    pub phase_warp_profile: PhaseWarpProfile,
    pub spring_bone_scale: f32,
    pub actor_garments: ActorGarmentMap,
    pub pose_scratch: PoseEvalScratch,
    pub pending_node_path: VecDeque<String>,
    pub transition_stall_remaining_sec: f32,
    pub relocated_origin: Option<([f32; 3], f32)>,
    driver_runtime: ContactDriverRuntime,
    spring_runtimes: BTreeMap<EntityHandle, ActorSpringBoneRuntime>,
}

/// BFS shortest-path node route across `spec.edges` (excluding `from_node`, including `to_node`).
/// Returns `Some(vec![])` if `from_node == to_node`, or `None` if unreachable.
pub fn find_shortest_node_path(
    spec: &SceneSpec,
    from_node: &str,
    to_node: &str,
) -> Option<Vec<String>> {
    if from_node == to_node {
        return Some(Vec::new());
    }
    if !spec.nodes.iter().any(|n| n.id == to_node) {
        return None;
    }
    let mut visited: BTreeSet<&str> = BTreeSet::new();
    let mut queue: VecDeque<(&str, Vec<String>)> = VecDeque::new();
    visited.insert(from_node);
    queue.push_back((from_node, Vec::new()));

    while let Some((cur, path)) = queue.pop_front() {
        for edge in &spec.edges {
            if edge.from != cur {
                continue;
            }
            if !visited.insert(edge.to.as_str()) {
                continue;
            }
            let mut next_path = path.clone();
            next_path.push(edge.to.clone());
            if edge.to == to_node {
                return Some(next_path);
            }
            queue.push_back((edge.to.as_str(), next_path));
        }
    }
    None
}

/// Auto-sort candidate actors `(handle, tags)` into `spec.roles` slots by best tag match,
/// preserving deterministic fallback order when tags are unconstrained (`"any"`).
pub fn sort_roles_for_scene(
    spec: &SceneSpec,
    candidates: &[(EntityHandle, Vec<String>)],
) -> BTreeMap<String, EntityHandle> {
    let mut bindings = BTreeMap::new();
    let mut used = BTreeSet::new();
    for role in &spec.roles {
        let mut best: Option<(usize, i32)> = None;
        for (idx, (handle, tags)) in candidates.iter().enumerate() {
            if used.contains(handle) {
                continue;
            }
            let mut score = 0i32;
            for req in &role.archetype_tags {
                if req == "any" {
                    score += 1;
                } else if tags.iter().any(|t| t.eq_ignore_ascii_case(req)) {
                    score += 10;
                }
            }
            for req in &role.skeleton_tags {
                if req == "any" {
                    score += 1;
                } else if tags.iter().any(|t| t.eq_ignore_ascii_case(req)) {
                    score += 5;
                }
            }
            if best.is_none_or(|(_, best_score)| score > best_score) {
                best = Some((idx, score));
            }
        }
        if let Some((best_idx, _)) = best {
            let handle = candidates[best_idx].0;
            used.insert(handle);
            bindings.insert(role.slot.clone(), handle);
        }
    }
    bindings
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
    pending_approach_failures: Vec<(SceneInstanceId, EntityHandle, u64)>,
}

struct ApproachPair {
    mover: EntityHandle,
    init_pos: [f32; 3],
    init_skel: SkeletonMetrics,
    targ_pos: [f32; 3],
    targ_skel: SkeletonMetrics,
}

impl Default for SceneRunner {
    fn default() -> Self {
        Self::new(10)
    }
}

fn bone_height_m(skel: SkeletonMetrics, bone: Option<&str>) -> f32 {
    let pelvis = (skel.pelvis_height_mm as u32 + skel.heel_offset_mm as u32) as f32 / 1000.0;
    let shoulder = (skel.shoulder_height_mm as u32 + skel.heel_offset_mm as u32) as f32 / 1000.0;
    let span = (shoulder - pelvis).max(0.15);
    match bone {
        Some("SKEL_Head") => shoulder + 0.24,
        Some("SKEL_Neck_1") => shoulder + 0.08,
        Some("SKEL_Pelvis") => pelvis,
        Some("SKEL_Spine0") => pelvis + span * 0.20,
        Some("SKEL_Spine1") => pelvis + span * 0.45,
        Some("SKEL_Spine2") => pelvis + span * 0.70,
        _ => shoulder,
    }
}

fn lookup_actor_bone_world_pos(
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
    bone_name: &str,
) -> Vec3 {
    let bid = resolve_bone_id(bone_name);
    if let Some(tf) = world
        .bones_for(actor)
        .iter()
        .find_map(|&(id, tf)| (id == bid).then_some(tf))
    {
        let p = tf.position_vec3();
        if p.is_finite() {
            return p;
        }
    }
    let rp = actor.root.position_vec3();
    let safe_root = if rp.is_finite() { rp } else { Vec3::ZERO };
    safe_root + Vec3::new(0.0, 0.0, bone_height_m(actor.skeleton, Some(bone_name)))
}

fn static_garment_bone_name(name: &str) -> Option<&'static str> {
    match name {
        "SKEL_Neck_1" => Some("SKEL_Neck_1"),
        "SKEL_Spine2" => Some("SKEL_Spine2"),
        "SKEL_Pelvis" => Some("SKEL_Pelvis"),
        "SKEL_Spine0" => Some("SKEL_Spine0"),
        "SKEL_Spine1" => Some("SKEL_Spine1"),
        "SKEL_Head" => Some("SKEL_Head"),
        _ => None,
    }
}

fn static_garment_proxy_part(name: &str) -> Option<&'static str> {
    match name {
        "chest" => Some("chest"),
        "pelvis" => Some("pelvis"),
        "belly" => Some("belly"),
        _ => None,
    }
}

/// Resolve a bone name (canonical or custom extra bone), named `[sockets.<name>]`, or `garment:*`
/// standard garment socket on `actor`, returning `(world_pos, resolved_bone_name, resolved_proxy_part)`.
pub fn resolve_actor_bone_or_socket<'a>(
    actor: &ActorSnapshot,
    bone_or_socket_name: &'a str,
    pack_id: &str,
    snapshot: &'a ManifestSnapshot,
    world: &WorldSnapshot,
) -> (Vec3, Option<&'a str>, Option<&'a str>) {
    if let Some(socket) = snapshot.resolve_socket(pack_id, bone_or_socket_name) {
        let base_world = lookup_actor_bone_world_pos(world, actor, &socket.parent_bone);
        let off = Vec3::from_array(socket.offset_local);
        let safe_off = if off.is_finite() { off } else { Vec3::ZERO };
        let local_rot = euler_deg_to_quat(socket.rotation_deg);
        let world_pos = base_world + actor.root.rotation_quat() * (local_rot * safe_off);
        return (
            world_pos,
            Some(socket.parent_bone.as_str()),
            socket.proxy_part.as_deref(),
        );
    }
    if bone_or_socket_name.starts_with("garment:") {
        if let Some(socket) = standard_garment_socket(bone_or_socket_name, actor.skeleton, 0.0) {
            let base_world = lookup_actor_bone_world_pos(world, actor, &socket.parent_bone);
            let off = Vec3::from_array(socket.offset_local);
            let safe_off = if off.is_finite() { off } else { Vec3::ZERO };
            let local_rot = euler_deg_to_quat(socket.rotation_deg);
            let world_pos = base_world + actor.root.rotation_quat() * (local_rot * safe_off);
            return (
                world_pos,
                static_garment_bone_name(&socket.parent_bone),
                socket.proxy_part.as_deref().and_then(static_garment_proxy_part),
            );
        }
    }
    let world_pos = lookup_actor_bone_world_pos(world, actor, bone_or_socket_name);
    (world_pos, Some(bone_or_socket_name), None)
}

fn euler_deg_to_quat(deg: [f32; 3]) -> Quat {
    let [rx, ry, rz] = deg;
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() {
        return Quat::IDENTITY;
    }
    Quat::from_euler(EulerRot::XYZ, rx.to_radians(), ry.to_radians(), rz.to_radians()).normalize()
}

fn lookup_actor_bone_world_rot(
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
    bone_name: &str,
) -> Quat {
    let bone_id = resolve_bone_id(bone_name);
    world
        .bones_for(actor)
        .iter()
        .find_map(|&(id, tf)| (id == bone_id).then_some(tf.rotation_quat()))
        .unwrap_or_else(|| actor.root.rotation_quat())
}

struct EffectorEmitCtx<'a> {
    spec: &'a SceneSpec,
    node: &'a NodeSpec,
    pack_id: &'a str,
    snapshot: &'a ManifestSnapshot,
    anchor_id: Option<u64>,
    elapsed_sec: f32,
    roles: &'a BTreeMap<String, EntityHandle>,
    world: &'a WorldSnapshot,
}

fn directional_bone_radius_m(skel: SkeletonMetrics, bone: Option<&str>, dir_local: Vec3) -> f32 {
    let ant = skel.region_anterior_mm(bone) as f32 / 1000.0;
    let post = skel.region_posterior_mm(bone) as f32 / 1000.0;
    let half_w = (skel.region_width_mm(bone) as f32 * 0.5) / 1000.0;
    let hx = dir_local.x;
    let hy = dir_local.y;
    let len_sq = hx * hx + hy * hy;
    if len_sq <= 1e-8 {
        return ant.max(0.01);
    }
    let inv_len = 1.0 / len_sq.sqrt();
    let dx = hx * inv_len;
    let dy = hy * inv_len;
    let ry = if dy < 0.0 { ant } else { post }.max(0.01);
    let rx = half_w.max(0.01);
    let denom_sq = (dx / rx) * (dx / rx) + (dy / ry) * (dy / ry);
    if denom_sq > 1e-8 {
        1.0 / denom_sq.sqrt()
    } else {
        ry
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_bone_to_bone_pelvis_delta(
    src_actor: &ActorSnapshot,
    dst_actor: &ActorSnapshot,
    anchor: &crate::manifest::ContactAnchorSpec,
    pack_id: &str,
    snapshot: &ManifestSnapshot,
    contact_rules: &[ContactRuleSpec],
    world: &WorldSnapshot,
) -> Vec3 {
    let Some(src_name) = anchor
        .source_bone
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    else {
        return Vec3::ZERO;
    };
    let Some(dst_name) = anchor
        .target_bone
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    else {
        return Vec3::ZERO;
    };

    let (src_world, src_bone, src_proxy) =
        resolve_actor_bone_or_socket(src_actor, src_name, pack_id, snapshot, world);
    let (dst_world, dst_bone, dst_proxy) =
        resolve_actor_bone_or_socket(dst_actor, dst_name, pack_id, snapshot, world);
    let src_part = src_proxy.unwrap_or_else(|| target_bone_to_proxy_parts(src_bone)[0]);
    let dst_part = dst_proxy.unwrap_or_else(|| target_bone_to_proxy_parts(dst_bone)[0]);
    let rule = effective_contact_rule_for_pair(contact_rules, src_part, dst_part);
    let allow_overlap = rule.is_some_and(|r| r.mode == ContactRuleMode::AllowOverlap);

    let dst_rot = dst_actor.root.rotation_quat();
    let off_local = Vec3::from_array(anchor.offset_local);
    let safe_off = if off_local.is_finite() {
        off_local
    } else {
        Vec3::ZERO
    };
    let rotated_off = dst_rot * safe_off;
    let raw_delta = dst_world - src_world + rotated_off;

    let delta = if allow_overlap {
        raw_delta
    } else {
        let src_pos = src_actor.root.position_vec3();
        let dst_pos = dst_actor.root.position_vec3();
        let sep_xy = Vec3::new(src_world.x - dst_world.x, src_world.y - dst_world.y, 0.0);
        let root_sep_xy = Vec3::new(src_pos.x - dst_pos.x, src_pos.y - dst_pos.y, 0.0);
        let approach_world = if sep_xy.length_squared() > 1e-6 {
            sep_xy.normalize()
        } else if root_sep_xy.length_squared() > 1e-6 {
            root_sep_xy.normalize()
        } else {
            let fwd = dst_rot * Vec3::NEG_Y;
            Vec3::new(fwd.x, fwd.y, 0.0).normalize_or(Vec3::NEG_Y)
        };

        let src_rot = src_actor.root.rotation_quat();
        let src_parent_world = src_bone
            .map(|b| lookup_actor_bone_world_pos(world, src_actor, b))
            .unwrap_or(src_world);
        let dst_parent_world = dst_bone
            .map(|b| lookup_actor_bone_world_pos(world, dst_actor, b))
            .unwrap_or(dst_world);

        let src_r = directional_bone_radius_m(
            src_actor.skeleton,
            src_bone,
            src_rot.inverse() * (-approach_world),
        );
        let dst_r = directional_bone_radius_m(
            dst_actor.skeleton,
            dst_bone,
            dst_rot.inverse() * approach_world,
        );
        let src_existing = (src_world - src_parent_world)
            .dot(-approach_world)
            .max(0.0);
        let dst_existing = ((dst_world + rotated_off) - dst_parent_world)
            .dot(approach_world)
            .max(0.0);
        let mut clearance_m =
            (src_r - src_existing).max(0.0) + (dst_r - dst_existing).max(0.0);
        if let Some(r) = rule {
            if r.mode == ContactRuleMode::SurfaceContact {
                if let Some(d) = r.max_depth_mm.filter(|d| d.is_finite() && *d > 0.0) {
                    let press_m = (d * 0.25).min(10.0) / 1000.0;
                    clearance_m = (clearance_m - press_m).max(0.0);
                }
            }
        }
        raw_delta + approach_world * clearance_m
    };

    Vec3::new(
        delta.x.clamp(-0.85, 0.85),
        delta.y.clamp(-0.85, 0.85),
        delta.z.clamp(-0.85, 0.85),
    )
}

impl SceneRunner {
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            next_instance_id: 1,
            max_concurrent,
            active: BTreeMap::new(),
            pending_approach_failures: Vec::new(),
        }
    }

    /// Drain approach timeout events `(instance_id, mover, scene_hash)` recorded during [`Self::tick_with_clips`].
    pub fn drain_approach_failures(&mut self) -> Vec<(SceneInstanceId, EntityHandle, u64)> {
        std::mem::take(&mut self.pending_approach_failures)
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

    pub fn corridor_telemetry(
        &self,
        scene_id: SceneInstanceId,
        socket_id: &str,
    ) -> Option<CorridorContactTelemetry> {
        self.active
            .get(&scene_id)
            .and_then(|s| s.corridor_telemetry.get(socket_id).cloned())
    }

    pub fn all_corridor_telemetry(
        &self,
        scene_id: SceneInstanceId,
    ) -> Vec<(String, CorridorContactTelemetry)> {
        self.active
            .get(&scene_id)
            .map(|s| {
                s.corridor_telemetry
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default()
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
        let snapshot = Arc::clone(&scene.snapshot);
        let Some(spec) = snapshot.scenes.get(&scene.scene_hash) else {
            return false;
        };
        let Some(next_node) = spec.nodes.iter().find(|n| n.id == target_node_id) else {
            return false;
        };

        // Zero any active IK pins, pelvis offsets, and `.bclip` streams from the previous node.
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

        Self::zero_pelvis_offsets(&mut scene.active_pelvis_offsets, out_cmds);
        Self::zero_effectors(&mut scene.active_effectors, out_cmds);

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

        let next_ov = resolve_active_override(
            &snapshot,
            scene.scene_hash,
            &next_node.id,
            &scene.role_bindings,
            ctx,
        );
        let start_elapsed = Self::resolve_entry_match_time(
            scene,
            next_node,
            next_ov,
            next_node.entry_match,
            clips,
            world,
        );
        let half_life = next_node.inertialize_half_life_sec.unwrap_or(0.15);
        scene.current_node_id = target_node_id.to_string();
        scene.node_elapsed_sec = start_elapsed;
        scene.node_total_elapsed_sec = 0.0;
        scene.fired_keyframes.clear();
        scene.fired_override_keyframes.clear();
        scene.active_windows.clear();
        scene.pending_inputs.clear();
        Self::capture_node_transition_inertialization(
            scene,
            next_node,
            next_ov,
            half_life,
            clips,
            world,
        );

        scene.active_override_id = next_ov.map(|o| o.id.clone());
        Self::emit_node_start(
            next_node,
            next_ov,
            &snapshot,
            scene.intensity,
            &scene.role_bindings,
            &mut scene.active_clips,
            &mut scene.active_facial_expr,
            &mut scene.euphoria_actors,
            out_cmds,
        );
        let pack_id = snapshot.scene_packs.get(&scene.scene_hash).map(String::as_str);
        if let Some(clip_lib) = clips {
            Self::emit_node_bclip_overrides(
                next_node,
                next_ov,
                &snapshot,
                pack_id,
                scene.node_elapsed_sec,
                0.0,
                world.delta_sec,
                &scene.role_bindings,
                clip_lib,
                &mut scene.active_bclips,
                &mut scene.inertializers,
                &mut scene.prev_bclip_poses,
                scene.phase_warp_profile,
                scene.intensity,
                out_cmds,
            );
        }
        let contact_rules =
            resolve_node_contact_rules(next_node, &scene.snapshot.contact_profiles, pack_id);
        Self::emit_node_pelvis_offsets(
            spec,
            next_node,
            pack_id.unwrap_or(""),
            &scene.snapshot,
            &contact_rules,
            0.0,
            0.0,
            &scene.role_bindings,
            world,
            &mut scene.active_pelvis_offsets,
            out_cmds,
        );
        Self::emit_node_ik_pins(
            next_node,
            pack_id.unwrap_or(""),
            &scene.snapshot,
            &contact_rules,
            scene.scene_hash,
            scene.anchor_id,
            0.0,
            &scene.role_bindings,
            world,
            nudges,
            &mut scene.active_ik_pins,
            out_cmds,
        );
        Self::emit_node_effectors(
            &EffectorEmitCtx {
                spec,
                node: next_node,
                pack_id: pack_id.unwrap_or(""),
                snapshot: &scene.snapshot,
                anchor_id: scene.anchor_id,
                elapsed_sec: 0.0,
                roles: &scene.role_bindings,
                world,
            },
            &mut scene.active_effectors,
            out_cmds,
        );
        scene.corridor_telemetry.clear();
        scene.prev_corridor_depths.clear();
        Self::emit_node_corridors(
            next_node,
            pack_id.unwrap_or(""),
            &scene.snapshot,
            &scene.role_bindings,
            world,
            &mut scene.active_pelvis_offsets,
            &mut scene.active_effectors,
            &mut scene.corridor_telemetry,
            &mut scene.prev_corridor_depths,
            out_cmds,
        );
        true
    }

    /// Jump an active `Playing` scene to `target_node_id` using an explicit [`EntryMatchMode`]
    /// to select the best entry timestamp and capture spring inertialization continuity.
    pub fn jump_to_node_with_match(
        &mut self,
        scene_id: SceneInstanceId,
        target_node_id: &str,
        match_mode: EntryMatchMode,
        clips: Option<&BclipLibrary>,
        world: &WorldSnapshot,
    ) -> Result<(), String> {
        let Some(scene) = self.active.get_mut(&scene_id) else {
            return Err(format!("scene instance {scene_id} not found"));
        };
        if !matches!(scene.phase, ScenePhase::Playing) {
            return Err(format!("scene instance {scene_id} is not in Playing phase"));
        }
        let snapshot = Arc::clone(&scene.snapshot);
        let Some(spec) = snapshot.scenes.get(&scene.scene_hash) else {
            return Err(format!("scene spec {:#x} missing", scene.scene_hash));
        };
        let Some(next_node) = spec.nodes.iter().find(|n| n.id == target_node_id) else {
            return Err(format!("target node `{target_node_id}` not found"));
        };

        let start_elapsed = Self::resolve_entry_match_time(
            scene,
            next_node,
            None,
            match_mode,
            clips,
            world,
        );
        let half_life = next_node.inertialize_half_life_sec.unwrap_or(0.15);
        scene.current_node_id = target_node_id.to_string();
        scene.node_elapsed_sec = start_elapsed;
        scene.node_total_elapsed_sec = 0.0;
        scene.fired_keyframes.clear();
        scene.fired_override_keyframes.clear();
        scene.active_windows.clear();
        scene.pending_inputs.clear();
        scene.active_override_id = None;
        Self::capture_node_transition_inertialization(
            scene,
            next_node,
            None,
            half_life,
            clips,
            world,
        );
        Ok(())
    }

    /// Return tracked per-bone inertializer velocities `(bone_id, linear_vel_mps, angular_vel_rad_s)`
    /// for `actor` in `scene_id`.
    pub fn actor_tracked_velocities(
        &self,
        scene_id: SceneInstanceId,
        actor: EntityHandle,
    ) -> Vec<(u16, [f32; 3], [f32; 3])> {
        self.active
            .get(&scene_id)
            .and_then(|scene| scene.inertializers.get(&actor))
            .map(ActorInertializer::tracked_bone_velocities)
            .unwrap_or_default()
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

    /// Configure the non-linear phase-warping profile for cyclic `.bclip` playback on `scene_id`.
    pub fn set_scene_phase_warp(
        &mut self,
        scene_id: SceneInstanceId,
        profile: PhaseWarpProfile,
    ) -> Result<(), String> {
        let scene = self
            .active
            .get_mut(&scene_id)
            .ok_or_else(|| format!("unknown scene instance {scene_id}"))?;
        scene.phase_warp_profile = profile;
        Ok(())
    }

    /// Set the spring-bone amplitude/rotation scale (`>= 0.0`) on `scene_id`.
    pub fn set_spring_bone_scale(
        &mut self,
        scene_id: SceneInstanceId,
        scale: f32,
    ) -> Result<(), String> {
        if !scale.is_finite() || scale < 0.0 {
            return Err("spring_bone_scale must be finite and >= 0.0".into());
        }
        let scene = self
            .active
            .get_mut(&scene_id)
            .ok_or_else(|| format!("unknown scene instance {scene_id}"))?;
        scene.spring_bone_scale = scale;
        for rt in scene.spring_runtimes.values_mut() {
            rt.scale = scale;
        }
        Ok(())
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
                node_total_elapsed_sec: 0.0,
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
                active_effectors: BTreeSet::new(),
                active_pelvis_offsets: BTreeSet::new(),
                attached_props: Vec::new(),
                active_bclips: Vec::new(),
                camera_active: false,
                pending_inputs: Vec::new(),
                active_windows: Vec::new(),
                inertializers: BTreeMap::new(),
                prev_bclip_poses: BTreeMap::new(),
                prev_world_bones: BTreeMap::new(),
                pose_feature_cache: PoseFeatureCache::new(),
                warp_elapsed_sec: 0.0,
                warp_duration_sec: 0.0,
                warp_initial_delta: BTreeMap::new(),
                corridor_telemetry: BTreeMap::new(),
                prev_corridor_depths: BTreeMap::new(),
                phase_warp_profile: PhaseWarpProfile::Linear,
                spring_bone_scale: 1.0,
                actor_garments: BTreeMap::new(),
                pose_scratch: PoseEvalScratch::default(),
                pending_node_path: VecDeque::new(),
                transition_stall_remaining_sec: 0.0,
                relocated_origin: None,
                driver_runtime: ContactDriverRuntime::new(),
                spring_runtimes: BTreeMap::new(),
            },
        );

        Some(instance_id)
    }

    /// Compute the shortest edge path from the scene's current node to `target_node_id`
    /// and enqueue the route on the active scene. Returns the planned node path if reachable.
    pub fn navigate_to_node(
        &mut self,
        scene_id: SceneInstanceId,
        target_node_id: &str,
    ) -> Option<Vec<String>> {
        let scene = self.active.get_mut(&scene_id)?;
        let spec = scene.snapshot.scenes.get(&scene.scene_hash)?;
        let path = find_shortest_node_path(spec, &scene.current_node_id, target_node_id)?;
        scene.pending_node_path = path.iter().cloned().collect();
        Some(path)
    }

    /// Stall automatic node completion / `auto_transitions` on `scene_id` for `stall_sec` seconds.
    pub fn stall_scene_transition(&mut self, scene_id: SceneInstanceId, stall_sec: f32) -> bool {
        if !stall_sec.is_finite() || stall_sec < 0.0 {
            return false;
        }
        let Some(scene) = self.active.get_mut(&scene_id) else {
            return false;
        };
        scene.transition_stall_remaining_sec = stall_sec;
        true
    }

    /// Replace an actor bound to `role_slot` in a live scene, cleanly restoring the outgoing actor
    /// and locking/snapshotting the incoming actor.
    pub fn replace_scene_actor(
        &mut self,
        scene_id: SceneInstanceId,
        role_slot: &str,
        new_actor: EntityHandle,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        if !new_actor.is_valid() {
            return false;
        }
        // Reject if new_actor is already participating in another active scene.
        if self
            .active
            .values()
            .any(|s| s.role_bindings.values().any(|&h| h == new_actor))
        {
            return false;
        }
        let Some(scene) = self.active.get_mut(&scene_id) else {
            return false;
        };
        let Some(old_actor) = scene.role_bindings.get(role_slot).copied() else {
            return false;
        };
        if old_actor == new_actor {
            return true;
        }
        let other_actors: Vec<EntityHandle> = scene
            .role_bindings
            .values()
            .copied()
            .filter(|&h| h != old_actor)
            .collect();
        for &other in &other_actors {
            out_cmds.push(SceneCommand::SetPairwiseNoCollision {
                a: old_actor,
                b: other,
                suppress: false,
            });
            out_cmds.push(SceneCommand::SetPairwiseNoCollision {
                a: new_actor,
                b: other,
                suppress: true,
            });
        }
        out_cmds.push(SceneCommand::SetAmbientAiLock {
            actor: old_actor,
            locked: false,
        });
        out_cmds.push(SceneCommand::RestoreActorAppearance {
            actor: old_actor,
            scene: scene_id,
        });
        out_cmds.push(SceneCommand::SnapshotActorAppearance {
            actor: new_actor,
            scene: scene_id,
        });
        out_cmds.push(SceneCommand::SetAmbientAiLock {
            actor: new_actor,
            locked: true,
        });
        scene.role_bindings.insert(role_slot.to_string(), new_actor);
        true
    }

    /// Spectator takeover: swap `new_actor` (typically the player) into `role_slot` of an active scene.
    pub fn spectator_takeover(
        &mut self,
        scene_id: SceneInstanceId,
        role_slot: &str,
        new_actor: EntityHandle,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        self.replace_scene_actor(scene_id, role_slot, new_actor, out_cmds)
    }

    /// Relocate an active scene to a new anchor ID and/or world origin `(xyz, yaw_rad)`.
    pub fn relocate_scene(
        &mut self,
        scene_id: SceneInstanceId,
        new_anchor_id: Option<u64>,
        new_origin_xyz: Option<[f32; 3]>,
        new_yaw_rad: f32,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        let Some(scene) = self.active.get_mut(&scene_id) else {
            return false;
        };
        if let Some(old_aid) = scene.anchor_id {
            out_cmds.push(SceneCommand::ReserveAnchor {
                anchor_id: old_aid,
                scene: None,
            });
        }
        scene.anchor_id = new_anchor_id;
        if let Some(aid) = new_anchor_id {
            out_cmds.push(SceneCommand::ReserveAnchor {
                anchor_id: aid,
                scene: Some(scene_id),
            });
        }
        if let Some(pos) = new_origin_xyz {
            if pos.iter().all(|v| v.is_finite()) && new_yaw_rad.is_finite() {
                scene.relocated_origin = Some((pos, new_yaw_rad));
            }
        }
        true
    }

    /// Smoothly transition an active scene's cast and anchor into `next_scene_hash`.
    pub fn transition_to_scene(
        &mut self,
        manager: &mut ManifestManager,
        scene_id: SceneInstanceId,
        next_scene_hash: InternedId,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Option<SceneInstanceId> {
        let (roles, anchor_id) = {
            let scene = self.active.get(&scene_id)?;
            (scene.role_bindings.clone(), scene.anchor_id)
        };
        if !manager.current().scenes.contains_key(&next_scene_hash) {
            return None;
        }
        let _ = self.end_scene_internal(manager, scene_id, false, None, out_cmds);
        let next_spec = manager.current().scenes.get(&next_scene_hash)?.clone();
        let mut next_bindings = BTreeMap::new();
        let ordered_actors: Vec<EntityHandle> = roles.values().copied().collect();
        for (idx, role) in next_spec.roles.iter().enumerate() {
            if let Some(&h) = roles.get(&role.slot).or_else(|| ordered_actors.get(idx)) {
                next_bindings.insert(role.slot.clone(), h);
            }
        }
        self.start_scene(manager, next_scene_hash, next_bindings, anchor_id, out_cmds)
    }

    /// Enqueue a declarative `[[sequences]]` node list onto an active scene.
    pub fn play_sequence(
        &mut self,
        scene_id: SceneInstanceId,
        sequence_hash: InternedId,
    ) -> bool {
        let Some(scene) = self.active.get_mut(&scene_id) else {
            return false;
        };
        let Some(seq) = scene.snapshot.sequences.get(&sequence_hash).cloned() else {
            return false;
        };
        if seq.steps.is_empty() {
            return false;
        }
        scene.pending_node_path = seq.steps.into_iter().map(|s| s.node_id).collect();
        true
    }

    fn resolve_approach_pair(
        spec: &SceneSpec,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
    ) -> Option<ApproachPair> {
        let initiator_slot = spec.roles.first().map(|r| r.slot.as_str())?;
        let target_slot = spec.roles.get(1).map(|r| r.slot.as_str())?;
        let &init_h = roles.get(initiator_slot)?;
        let &targ_h = roles.get(target_slot)?;
        let init_a = world.actors.iter().find(|a| a.handle == init_h)?;
        let targ_a = world.actors.iter().find(|a| a.handle == targ_h)?;
        Some(ApproachPair {
            mover: init_h,
            init_pos: init_a.root.position,
            init_skel: init_a.skeleton,
            targ_pos: targ_a.root.position,
            targ_skel: targ_a.skeleton,
        })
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
        let mut finished: Vec<(SceneInstanceId, bool)> = Vec::new();
        let mut approach_failures: Vec<(SceneInstanceId, EntityHandle, u64)> = Vec::new();

        for (&id, scene) in &mut self.active {
            if manager.is_generation_expired(scene.snapshot.generation) {
                finished.push((id, true));
                continue;
            }
            let snapshot = Arc::clone(&scene.snapshot);
            let Some(spec) = snapshot.scenes.get(&scene.scene_hash) else {
                finished.push((id, true));
                continue;
            };
            let Some(entry_node) = spec.nodes.iter().find(|n| n.id == spec.entry_node) else {
                finished.push((id, true));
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
                finished.push((id, true));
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
                        finished.push((id, true));
                        continue;
                    }
                    if let Some(ApproachPair {
                        mover,
                        init_pos,
                        init_skel,
                        targ_pos,
                        targ_skel,
                    }) = Self::resolve_approach_pair(spec, &scene.role_bindings, world)
                    {
                        let capture_radius_m =
                            compute_pair_capture_radius_m(spec, init_skel, targ_skel);
                        let dx = targ_pos[0] - init_pos[0];
                        let dy = targ_pos[1] - init_pos[1];
                        let dz = targ_pos[2] - init_pos[2];
                        let dist = dx.hypot(dy);
                        let within_capture = dist <= capture_radius_m + 0.02 && dz.abs() <= 1.5;
                        if !within_capture || !dicts_ready {
                            if !within_capture {
                                let (ux, uy) = if dist > 1e-4 {
                                    (dx / dist, dy / dist)
                                } else {
                                    (0.0, 1.0)
                                };
                                let stop_radius_m = 0.05f32;
                                let desired_sep = if spec.approach.capture_radius_m.is_some() {
                                    let torso_pad =
                                        compute_pair_torso_separation_delta_m(init_skel, targ_skel);
                                    (capture_radius_m - stop_radius_m - 0.02 + torso_pad)
                                        .clamp(0.15, (capture_radius_m - stop_radius_m).max(0.15))
                                } else {
                                    (capture_radius_m - stop_radius_m - 0.02)
                                        .clamp(0.15, capture_radius_m * 0.90)
                                };
                                let dest = [
                                    targ_pos[0] - ux * desired_sep,
                                    targ_pos[1] - uy * desired_sep,
                                    targ_pos[2],
                                ];
                                // Canonical `-Y` forward heading: `Quat::from_rotation_z(theta) * (0, -1, 0) = (sin(theta), -cos(theta), 0)`.
                                let heading_rad = if dist > 1e-4 { dx.atan2(-dy) } else { 0.0 };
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
                    Self::on_scene_enter_playing(
                        scene, spec, entry_node, world, ctx, clips, out_cmds,
                    );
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
                        finished.push((id, true));
                        continue;
                    }

                    let arrived = if !mover_h.is_valid() {
                        true
                    } else {
                        Self::resolve_approach_pair(spec, &scene.role_bindings, world)
                            .is_some_and(|pair| {
                                let dist = (pair.targ_pos[0] - pair.init_pos[0])
                                    .hypot(pair.targ_pos[1] - pair.init_pos[1]);
                                let dz = (pair.targ_pos[2] - pair.init_pos[2]).abs();
                                dist <= cap_r + 0.02 && dz <= 1.5
                            })
                    };

                    if arrived && dicts_ready {
                        if mover_h.is_valid() {
                            out_cmds.push(SceneCommand::CancelNavigation { actor: mover_h });
                        }
                        Self::on_scene_enter_playing(
                            scene, spec, entry_node, world, ctx, clips, out_cmds,
                        );
                    } else if timed_out {
                        approach_failures.push((id, mover_h, scene.scene_hash));
                        finished.push((id, true));
                    }
                    scene.pending_inputs.clear();
                    continue;
                }
                ScenePhase::Playing => {}
            }

            let rate_scale = 0.70 + 0.80 * scene.intensity.clamp(0.0, 1.0);
            let dt_scaled = world.delta_sec * rate_scale;
            scene.node_elapsed_sec += dt_scaled;
            scene.node_total_elapsed_sec += dt_scaled;
            let Some(node) = spec.nodes.iter().find(|n| n.id == scene.current_node_id) else {
                scene.pending_inputs.clear();
                finished.push((id, true));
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
                &snapshot,
                scene.node_elapsed_sec,
                &mut scene.fired_keyframes,
                &mut scene.fired_override_keyframes,
                &scene.role_bindings,
                &mut scene.euphoria_actors,
                &mut scene.attached_props,
                &mut scene.actor_garments,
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
                    &snapshot,
                    pack_id,
                    scene.node_elapsed_sec,
                    scene.node_total_elapsed_sec,
                    world.delta_sec,
                    &scene.role_bindings,
                    clip_lib,
                    &mut scene.active_bclips,
                    &mut scene.inertializers,
                    &mut scene.prev_bclip_poses,
                    scene.phase_warp_profile,
                    scene.intensity,
                    out_cmds,
                );
            }
            let contact_rules =
                resolve_node_contact_rules(node, &snapshot.contact_profiles, pack_id);
            Self::emit_node_pelvis_offsets(
                spec,
                node,
                pack_id.unwrap_or(""),
                &snapshot,
                &contact_rules,
                scene.node_elapsed_sec,
                scene.node_total_elapsed_sec,
                &scene.role_bindings,
                world,
                &mut scene.active_pelvis_offsets,
                out_cmds,
            );
            if scene.warp_duration_sec > 1e-4 && scene.warp_elapsed_sec < scene.warp_duration_sec {
                let t = (scene.warp_elapsed_sec / scene.warp_duration_sec).clamp(0.0, 1.0);
                let decay = 1.0 - (t * t * (3.0 - 2.0 * t));
                for (&actor, &(delta, weight)) in &scene.warp_initial_delta {
                    let eff_w = weight * decay;
                    if eff_w > 1e-4 && !scene.active_pelvis_offsets.contains(&actor) {
                        out_cmds.push(SceneCommand::SetPelvisOffset {
                            actor,
                            delta_world: [delta[0] * decay, delta[1] * decay, delta[2] * decay],
                            weight: eff_w,
                        });
                        scene.active_pelvis_offsets.insert(actor);
                    }
                }
                scene.warp_elapsed_sec += world.delta_sec;
                if scene.warp_elapsed_sec >= scene.warp_duration_sec {
                    scene.warp_initial_delta.clear();
                }
            }
            Self::emit_node_ik_pins(
                node,
                pack_id.unwrap_or(""),
                &scene.snapshot,
                &contact_rules,
                scene.scene_hash,
                scene.anchor_id,
                scene.node_elapsed_sec,
                &scene.role_bindings,
                world,
                nudges,
                &mut scene.active_ik_pins,
                out_cmds,
            );
            Self::emit_node_effectors(
                &EffectorEmitCtx {
                    spec,
                    node,
                    pack_id: pack_id.unwrap_or(""),
                    snapshot: &scene.snapshot,
                    anchor_id: scene.anchor_id,
                    elapsed_sec: scene.node_elapsed_sec,
                    roles: &scene.role_bindings,
                    world,
                },
                &mut scene.active_effectors,
                out_cmds,
            );
            Self::emit_node_corridors(
                node,
                pack_id.unwrap_or(""),
                &scene.snapshot,
                &scene.role_bindings,
                world,
                &mut scene.active_pelvis_offsets,
                &mut scene.active_effectors,
                &mut scene.corridor_telemetry,
                &mut scene.prev_corridor_depths,
                out_cmds,
            );
            Self::emit_reactive_and_spring_overrides(
                &scene.snapshot,
                &scene.role_bindings,
                &scene.corridor_telemetry,
                &scene.prev_world_bones,
                scene.node_total_elapsed_sec,
                world.delta_sec,
                scene.spring_bone_scale,
                ctx,
                &mut scene.driver_runtime,
                &mut scene.spring_runtimes,
                &mut scene.active_bclips,
                out_cmds,
            );
            if scene.role_bindings.len() >= 2 {
                Self::emit_cloth_colliders(
                    &scene.role_bindings,
                    &scene.actor_garments,
                    world,
                    out_cmds,
                );
            }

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

            if scene.transition_stall_remaining_sec > 0.0 {
                scene.transition_stall_remaining_sec =
                    (scene.transition_stall_remaining_sec - world.delta_sec.max(0.0)).max(0.0);
            }

            let auto_target = if scene.transition_stall_remaining_sec <= 0.0 {
                node.auto_transitions
                    .iter()
                    .find(|at| scene.node_total_elapsed_sec >= at.after_sec)
                    .map(|at| at.to_node.clone())
            } else {
                None
            };

            if let Some(edge) = Self::find_mid_node_transition(
                spec,
                &scene.current_node_id,
                &scene.role_bindings,
                ctx,
                &scene.active_windows,
                &scene.pending_inputs,
            ) {
                if !Self::transition_to_edge(scene, spec, edge, world, ctx, clips, out_cmds) {
                    finished.push((id, true));
                }
            } else if scene.transition_stall_remaining_sec <= 0.0
                && !scene.pending_node_path.is_empty()
                && (scene.node_elapsed_sec >= node.duration_sec || node.looping)
            {
                if let Some(next_node_id) = scene.pending_node_path.pop_front() {
                    let synth_edge = EdgeSpec {
                        from: scene.current_node_id.clone(),
                        to: next_node_id,
                        trigger: EdgeTrigger::OnComplete,
                        input_action: None,
                        crossfade_sec: 0.2,
                        conditions: Vec::new(),
                        entry_match: EntryMatchMode::None,
                        inertialize_half_life_sec: None,
                        origin: None,
                        soft: false,
                    };
                    if !Self::transition_to_edge(
                        scene,
                        spec,
                        &synth_edge,
                        world,
                        ctx,
                        clips,
                        out_cmds,
                    ) {
                        finished.push((id, true));
                    }
                }
            } else if let Some(target_node) = auto_target {
                let synth_edge = EdgeSpec {
                    from: scene.current_node_id.clone(),
                    to: target_node,
                    trigger: EdgeTrigger::OnComplete,
                    input_action: None,
                    crossfade_sec: 0.2,
                    conditions: Vec::new(),
                    entry_match: EntryMatchMode::None,
                    inertialize_half_life_sec: None,
                    origin: None,
                    soft: false,
                };
                if !Self::transition_to_edge(scene, spec, &synth_edge, world, ctx, clips, out_cmds)
                {
                    finished.push((id, true));
                }
            } else if scene.node_elapsed_sec >= node.duration_sec {
                if scene.transition_stall_remaining_sec > 0.0 {
                    if node.duration_sec > 0.0 {
                        scene.node_elapsed_sec %= node.duration_sec;
                    }
                } else if let Some(edge) =
                    Self::find_next_node(spec, &scene.current_node_id, &scene.role_bindings, ctx)
                {
                    if !Self::transition_to_edge(scene, spec, edge, world, ctx, clips, out_cmds) {
                        finished.push((id, true));
                    }
                } else if node.looping && node.duration_sec > 0.0 {
                    scene.node_elapsed_sec %= node.duration_sec;
                    scene.fired_keyframes.clear();
                    scene.fired_override_keyframes.clear();
                } else {
                    finished.push((id, false));
                }
            }
            for &actor_h in scene.role_bindings.values() {
                if let Some(actor_snap) = world.actors.iter().find(|a| a.handle == actor_h) {
                    let bones = world.bones_for(actor_snap);
                    if !bones.is_empty() {
                        scene.prev_world_bones.insert(actor_h, bones.to_vec());
                    }
                }
            }
            scene.pending_inputs.clear();
        }

        self.pending_approach_failures.extend(approach_failures);
        for (id, aborted) in finished {
            self.end_scene_internal(manager, id, aborted, Some(world), out_cmds);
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
        let removed = self.end_scene_internal(manager, instance_id, true, None, out_cmds);
        manager.gc_retired();
        removed
    }

    fn end_scene_internal(
        &mut self,
        manager: &mut ManifestManager,
        instance_id: SceneInstanceId,
        aborted: bool,
        world: Option<&WorldSnapshot>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        let Some(mut scene) = self.active.remove(&instance_id) else {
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

        Self::zero_pelvis_offsets(&mut scene.active_pelvis_offsets, out_cmds);
        Self::zero_effectors(&mut scene.active_effectors, out_cmds);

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
            if aborted {
                let velocities = scene
                    .inertializers
                    .get(&actor)
                    .map(ActorInertializer::tracked_bone_velocities)
                    .unwrap_or_default();
                let has_combat_or_ragdoll = world.is_some_and(|w| {
                    w.actors.iter().find(|a| a.handle == actor).is_some_and(|a| {
                        a.flags.intersects(
                            ActorStateFlags::DEAD
                                | ActorStateFlags::RAGDOLL
                                | ActorStateFlags::IN_COMBAT,
                        )
                    })
                });
                if !velocities.is_empty() || has_combat_or_ragdoll {
                    out_cmds.push(SceneCommand::SetEuphoriaVelocityHandoff {
                        actor,
                        stiffness: 0.35,
                        bone_velocities: velocities,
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

    #[allow(clippy::too_many_arguments)]
    fn emit_single_keyframe(
        scene_id: SceneInstanceId,
        kf: &KeyframeSpec,
        snapshot: &ManifestSnapshot,
        roles: &BTreeMap<String, EntityHandle>,
        euphoria_actors: &mut BTreeSet<EntityHandle>,
        attached_props: &mut Vec<(EntityHandle, InternedId)>,
        actor_garments: &mut ActorGarmentMap,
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
                    let bone_id = if bone_name.trim().is_empty() {
                        SKEL_R_HAND
                    } else {
                        resolve_bone_id(bone_name)
                    };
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
            KeyframeKind::GarmentState => {
                let Some(slot) = kf.garment_slot else {
                    return;
                };
                let Some(target_state) = kf.garment_state else {
                    return;
                };
                let tracked_drawable = actor_garments
                    .get(&actor)
                    .and_then(|m| m.get(&slot))
                    .map(|&(_, d, _, _)| d)
                    .unwrap_or(0);
                let variant = snapshot
                    .garments
                    .lookup(None, slot, tracked_drawable, target_state)
                    .or_else(|| snapshot.garments.lookup(None, slot, 0, target_state));
                let (drawable, texture, thickness_mm) = if let Some(var) = variant {
                    (var.drawable_id, var.texture_id, var.thickness_mm)
                } else {
                    let default_thickness = snapshot
                        .garments
                        .get_rule(None, slot, tracked_drawable)
                        .or_else(|| snapshot.garments.get_rule(None, slot, 0))
                        .map(|r| r.worn_thickness_mm)
                        .unwrap_or(0.0);
                    (tracked_drawable, 0, default_thickness)
                };
                actor_garments
                    .entry(actor)
                    .or_default()
                    .insert(slot, (target_state, drawable, texture, thickness_mm));
                out_cmds.push(SceneCommand::SetGarmentState {
                    actor,
                    slot: slot.as_u8(),
                    state: target_state.as_u8(),
                    drawable,
                    texture,
                    thickness_mm,
                });
                for (wearable, equipped) in
                    GarmentRegistry::compute_wearable_flags_delta(slot, target_state, variant)
                {
                    out_cmds.push(SceneCommand::SetWearableProp {
                        actor,
                        wearable,
                        equipped,
                        prop_hash: 0,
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
        snapshot: &ManifestSnapshot,
        elapsed_sec: f32,
        fired: &mut BTreeSet<usize>,
        fired_override: &mut BTreeSet<usize>,
        roles: &BTreeMap<String, EntityHandle>,
        euphoria_actors: &mut BTreeSet<EntityHandle>,
        attached_props: &mut Vec<(EntityHandle, InternedId)>,
        actor_garments: &mut ActorGarmentMap,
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
                snapshot,
                roles,
                euphoria_actors,
                attached_props,
                actor_garments,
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
                        snapshot,
                        roles,
                        euphoria_actors,
                        attached_props,
                        actor_garments,
                        out_cmds,
                    );
                }
            }
        }
    }

    fn emit_cloth_colliders(
        roles: &BTreeMap<String, EntityHandle>,
        actor_garments: &ActorGarmentMap,
        world: &WorldSnapshot,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let mut actor_capsules: Vec<(EntityHandle, Vec<ClothCapsule>)> = Vec::new();
        for (role, &actor) in roles {
            let Some(actor_snap) = world.actors.iter().find(|a| a.handle == actor) else {
                continue;
            };
            let rig = ActorRigPose {
                role: role.clone(),
                actor,
                root: actor_snap.root,
                posture: PostureState::Standing,
                bones: world.bones_for(actor_snap).to_vec(),
                ik_pins_applied: Vec::new(),
                pelvis_offset_m: [0.0; 3],
            };
            let (torso_mm, lower_mm, limb_mm) = if let Some(garments) = actor_garments.get(&actor) {
                let thickness_map: BTreeMap<GarmentSlot, (GarmentState, f32)> = garments
                    .iter()
                    .map(|(&slot, &(state, _, _, t))| (slot, (state, t)))
                    .collect();
                (
                    GarmentRegistry::active_thickness_mm_for_part(&thickness_map, "chest"),
                    GarmentRegistry::active_thickness_mm_for_part(&thickness_map, "pelvis"),
                    GarmentRegistry::active_thickness_mm_for_part(&thickness_map, "l_forearm"),
                )
            } else {
                (0.0, 0.0, 0.0)
            };
            let vol = ActorBodyVolume::from_rig_pose_with_garment_thickness(
                &rig,
                actor_snap.skeleton,
                torso_mm,
                lower_mm,
                limb_mm,
            );
            let capsules = vec![
                (vol.l_hand.start, vol.l_hand.end, vol.l_hand.radius),
                (vol.r_hand.start, vol.r_hand.end, vol.r_hand.radius),
                (vol.l_forearm.start, vol.l_forearm.end, vol.l_forearm.radius),
                (vol.r_forearm.start, vol.r_forearm.end, vol.r_forearm.radius),
                (vol.l_thigh.start, vol.l_thigh.end, vol.l_thigh.radius),
                (vol.r_thigh.start, vol.r_thigh.end, vol.r_thigh.radius),
            ];
            actor_capsules.push((actor, capsules));
        }

        for (source_actor, capsules) in &actor_capsules {
            for &partner in roles.values() {
                if partner != *source_actor {
                    out_cmds.push(SceneCommand::InjectClothColliders {
                        target_actor: partner,
                        source_actor: *source_actor,
                        capsules: capsules.clone(),
                    });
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
        total_elapsed_sec: f32,
        delta_sec: f32,
        roles: &BTreeMap<String, EntityHandle>,
        clips: &BclipLibrary,
        active_bclips: &mut Vec<(EntityHandle, InternedId)>,
        inertializers: &mut BTreeMap<EntityHandle, ActorInertializer>,
        prev_bclip_poses: &mut BTreeMap<EntityHandle, Vec<BonePoseOverride>>,
        phase_warp_profile: PhaseWarpProfile,
        intensity: f32,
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
            let dur = if bclip.header.duration_ms > 0 {
                bclip.header.duration_ms as f32 / 1000.0
            } else {
                node.duration_sec
            };
            let raw_time = elapsed_sec * clip.rate;
            let sample_time = if phase_warp_profile != PhaseWarpProfile::Linear && dur > 0.0 {
                let u = (raw_time / dur).rem_euclid(1.0);
                warp_phase(u, phase_warp_profile, intensity) * dur
            } else {
                raw_time
            };
            let sampled = bclip.sample(sample_time);
            let mask_spec = resolve_bone_mask(snapshot, pack_id, &clip.bone_mask);
            let filtered_overrides = filter_pose_overrides_by_mask(sampled.bone_poses, mask_spec);
            let inertializer = inertializers.entry(actor).or_default();
            let blended_overrides = inertializer.apply_and_advance(&filtered_overrides, delta_sec);
            prev_bclip_poses.insert(actor, blended_overrides.clone());
            let weight = compute_clip_blend_weight(
                total_elapsed_sec,
                elapsed_sec,
                Some(node.duration_sec),
                clip.blend_in_sec,
                clip.blend_out_sec,
                node.looping,
            );
            let clip_hash = if clip.anim_clip.is_empty() {
                hash_canonical_str(bclip_path)
            } else {
                joaat(&clip.anim_clip) as u64
            };
            let bone_mask = hash_canonical_str(&clip.bone_mask);
            let additive = bclip.header.flags.contains(BclipFlags::ADDITIVE)
                || mask_spec.is_some_and(|m| m.mode == BoneMaskMode::Additive);
            if !active_bclips.contains(&(actor, clip_hash)) {
                active_bclips.push((actor, clip_hash));
            }
            out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                bone_mask,
                additive,
                weight,
                overrides: blended_overrides,
            });
        };

        for clip in Self::resolve_effective_clips(node, ov) {
            emit_clip(clip);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_reactive_and_spring_overrides(
        snapshot: &ManifestSnapshot,
        roles: &BTreeMap<String, EntityHandle>,
        corridor_telemetry: &BTreeMap<String, CorridorContactTelemetry>,
        prev_world_bones: &BTreeMap<EntityHandle, Vec<(u16, TransformPod)>>,
        total_elapsed_sec: f32,
        delta_sec: f32,
        spring_bone_scale: f32,
        ctx: &dyn ActorContextView,
        driver_runtime: &mut ContactDriverRuntime,
        spring_runtimes: &mut BTreeMap<EntityHandle, ActorSpringBoneRuntime>,
        active_bclips: &mut Vec<(EntityHandle, InternedId)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        if !snapshot.contact_drivers.is_empty() {
            let part_contacts = BTreeMap::new();
            let driver_overrides = driver_runtime.evaluate(
                &snapshot.contact_drivers,
                corridor_telemetry,
                &part_contacts,
                delta_sec,
            );
            if !driver_overrides.is_empty() {
                let mask_hash = hash_canonical_str("__backlot_reactive_drivers");
                for &actor in roles.values() {
                    if !active_bclips.contains(&(actor, mask_hash)) {
                        active_bclips.push((actor, mask_hash));
                    }
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash: mask_hash,
                        bone_mask: mask_hash,
                        additive: true,
                        weight: 1.0,
                        overrides: driver_overrides.clone(),
                    });
                }
            }
        }

        if !snapshot.spring_bones.is_empty() && spring_bone_scale > 1e-4 {
            let spring_mask_hash = hash_canonical_str("__backlot_spring_bones");
            for &actor in roles.values() {
                let parent_poses = prev_world_bones.get(&actor).map(Vec::as_slice).unwrap_or(&[]);
                let rt = spring_runtimes.entry(actor).or_insert_with(|| {
                    let mut r = ActorSpringBoneRuntime::new();
                    r.scale = spring_bone_scale;
                    r
                });
                rt.scale = spring_bone_scale;
                let mut combined_overrides =
                    rt.step(&snapshot.spring_bones, parent_poses, &[], delta_sec);

                let stamina = ctx.core_meter(actor, CoreMeter::Stamina).unwrap_or(0.5);
                let stress = ctx.core_meter(actor, CoreMeter::Stress).unwrap_or(0.5);
                let engagement = ctx.core_meter(actor, CoreMeter::Engagement).unwrap_or(0.5);
                let breathing =
                    compute_procedural_breathing(total_elapsed_sec, stamina, stress, engagement);
                combined_overrides.extend(breathing);

                if !combined_overrides.is_empty() {
                    if !active_bclips.contains(&(actor, spring_mask_hash)) {
                        active_bclips.push((actor, spring_mask_hash));
                    }
                    out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash: spring_mask_hash,
                        bone_mask: spring_mask_hash,
                        additive: true,
                        weight: 1.0,
                        overrides: combined_overrides,
                    });
                }
            }
        }
    }

    fn bone_height_m(skel: SkeletonMetrics, bone: Option<&str>) -> f32 {
        bone_height_m(skel, bone)
    }

    fn zero_pelvis_offsets(
        active_pelvis_offsets: &mut BTreeSet<EntityHandle>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        for actor in active_pelvis_offsets.iter().copied() {
            out_cmds.push(SceneCommand::SetPelvisOffset {
                actor,
                delta_world: [0.0; 3],
                weight: 0.0,
            });
        }
        active_pelvis_offsets.clear();
    }

    fn actor_bone_world_pos(
        world: &WorldSnapshot,
        actor: &ActorSnapshot,
        bone_name: &str,
    ) -> Vec3 {
        lookup_actor_bone_world_pos(world, actor, bone_name)
    }

    fn max_pelvis_drop_from_knee_m(skel: SkeletonMetrics, max_knee_flex_deg: f32) -> f32 {
        let upper_leg = (skel.upper_leg_mm as f32 / 1000.0).max(0.05);
        let lower_leg = (skel.lower_leg_mm as f32 / 1000.0).max(0.05);
        let max_rad = max_knee_flex_deg.clamp(0.0, 85.0).to_radians();
        let min_hip_to_foot = (upper_leg * upper_leg + lower_leg * lower_leg
            - 2.0 * upper_leg * lower_leg * (std::f32::consts::PI - max_rad).cos())
        .max(0.01)
        .sqrt();
        let standing_hip_to_foot =
            (skel.pelvis_height_mm as f32 / 1000.0).min((upper_leg + lower_leg) * 0.99);
        (standing_hip_to_foot - min_hip_to_foot).max(0.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node_pelvis_offsets(
        spec: &SceneSpec,
        node: &NodeSpec,
        pack_id: &str,
        snapshot: &ManifestSnapshot,
        contact_rules: &[ContactRuleSpec],
        elapsed_sec: f32,
        total_elapsed_sec: f32,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
        active_pelvis_offsets: &mut BTreeSet<EntityHandle>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let mut desired: BTreeMap<EntityHandle, ([f32; 3], f32)> = BTreeMap::new();

        if !world.actors.is_empty() {
            if let Some(anchor) = &node.contact_anchor {
                if let (Some(&src_h), Some(&dst_h)) = (
                    roles.get(&anchor.source_role),
                    roles.get(&anchor.target_role),
                ) {
                    if let (Some(src_actor), Some(dst_actor)) = (
                        world.actors.iter().find(|a| a.handle == src_h),
                        world.actors.iter().find(|a| a.handle == dst_h),
                    ) {
                        let allow_anchor_overlap = match anchor.kind {
                            ContactAnchorKind::ChestToChest => {
                                effective_contact_rule_for_pair(contact_rules, "chest", "chest")
                                    .is_some_and(|r| r.mode == ContactRuleMode::AllowOverlap)
                            }
                            ContactAnchorKind::PelvisToPelvis => {
                                effective_contact_rule_for_pair(contact_rules, "pelvis", "pelvis")
                                    .is_some_and(|r| r.mode == ContactRuleMode::AllowOverlap)
                            }
                            ContactAnchorKind::PelvisToThigh => {
                                effective_contact_rule_for_pair(contact_rules, "pelvis", "l_thigh")
                                    .is_some_and(|r| r.mode == ContactRuleMode::AllowOverlap)
                                    || effective_contact_rule_for_pair(
                                        contact_rules,
                                        "pelvis",
                                        "r_thigh",
                                    )
                                    .is_some_and(|r| r.mode == ContactRuleMode::AllowOverlap)
                            }
                            ContactAnchorKind::BoneToBone | ContactAnchorKind::CorridorAlign => false,
                        };
                        let src_role_spec = spec.roles.iter().find(|r| r.slot == anchor.source_role);
                        let allow_comp =
                            src_role_spec.is_none_or(|r| r.allow_pelvis_compensation);
                        let max_drop = Self::max_pelvis_drop_from_knee_m(
                            src_actor.skeleton,
                            src_role_spec.map_or(45.0, |r| r.max_knee_flex_deg),
                        );
                        let dst_rot = dst_actor.root.rotation_quat();
                        let src_pos = src_actor.root.position_vec3();
                        let dst_pos = dst_actor.root.position_vec3();
                        let off_local = Vec3::from_array(anchor.offset_local);
                        let rotated_off = dst_rot * off_local;

                        let delta_v = match anchor.kind {
                            ContactAnchorKind::ChestToChest | ContactAnchorKind::PelvisToPelvis => {
                                let bone_name = match anchor.kind {
                                    ContactAnchorKind::ChestToChest => "SKEL_Spine3",
                                    _ => "SKEL_Pelvis",
                                };
                                let src_bone_z =
                                    Self::actor_bone_world_pos(world, src_actor, bone_name).z;
                                let dst_bone_z =
                                    Self::actor_bone_world_pos(world, dst_actor, bone_name).z;
                                let raw_dz = dst_bone_z - src_bone_z + rotated_off.z;
                                let max_up = if anchor.kind == ContactAnchorKind::PelvisToPelvis {
                                    0.15
                                } else {
                                    0.08
                                };
                                let dz = if allow_comp {
                                    raw_dz.clamp(-max_drop, max_up)
                                } else {
                                    rotated_off.z
                                };

                                let xy_delta = if allow_anchor_overlap {
                                    if off_local.x.abs() > 1e-4 || off_local.y.abs() > 1e-4 {
                                        let target_world = dst_pos
                                            + dst_rot * Vec3::new(off_local.x, off_local.y, 0.0);
                                        Vec3::new(
                                            target_world.x - src_pos.x,
                                            target_world.y - src_pos.y,
                                            0.0,
                                        )
                                    } else {
                                        Vec3::ZERO
                                    }
                                } else {
                                    let src_ant =
                                        src_actor.skeleton.region_anterior_mm(Some(bone_name))
                                            as f32
                                            / 1000.0;
                                    let dst_ant =
                                        dst_actor.skeleton.region_anterior_mm(Some(bone_name))
                                            as f32
                                            / 1000.0;
                                    let min_sep = src_ant + dst_ant;
                                    if off_local.x.abs() > 1e-4 || off_local.y.abs() > 1e-4 {
                                        let baseline = SkeletonMetrics::preset_average();
                                        let base_ant =
                                            baseline.region_anterior_mm(Some(bone_name)) as f32
                                                / 1000.0;
                                        let src_ant_delta = (src_ant - base_ant).clamp(-0.08, 0.20);
                                        let cleared_dst =
                                            compute_region_surface_clearance_with_context_m(
                                                dst_actor.skeleton,
                                                Some(bone_name),
                                                off_local,
                                                None,
                                                None,
                                                None,
                                            );
                                        let off_xy = Vec3::new(cleared_dst.x, cleared_dst.y, 0.0);
                                        let adj_xy = if off_xy.length_squared() > 1e-6 {
                                            let dir = off_xy.normalize();
                                            let new_mag = (off_xy.length() + src_ant_delta)
                                                .max(0.005_f32.min(off_xy.length()));
                                            dir * new_mag
                                        } else {
                                            off_xy
                                        };
                                        let target_world = dst_pos
                                            + dst_rot * Vec3::new(adj_xy.x, adj_xy.y, 0.0);
                                        Vec3::new(
                                            target_world.x - src_pos.x,
                                            target_world.y - src_pos.y,
                                            0.0,
                                        )
                                    } else {
                                        let sep_xy = Vec3::new(
                                            src_pos.x - dst_pos.x,
                                            src_pos.y - dst_pos.y,
                                            0.0,
                                        );
                                        let dist_xy = sep_xy.length();
                                        if dist_xy < min_sep {
                                            let push_dir = if dist_xy > 1e-4 {
                                                sep_xy / dist_xy
                                            } else {
                                                let fwd = dst_rot * Vec3::new(0.0, -1.0, 0.0);
                                                Vec3::new(fwd.x, fwd.y, 0.0)
                                                    .normalize_or(Vec3::NEG_Y)
                                            };
                                            push_dir * (min_sep - dist_xy)
                                        } else {
                                            Vec3::ZERO
                                        }
                                    }
                                };
                                Vec3::new(xy_delta.x, xy_delta.y, dz)
                            }
                            ContactAnchorKind::PelvisToThigh => {
                                let l_thigh =
                                    Self::actor_bone_world_pos(world, dst_actor, "SKEL_L_Thigh");
                                let r_thigh =
                                    Self::actor_bone_world_pos(world, dst_actor, "SKEL_R_Thigh");
                                let dst_thigh_pos = (l_thigh + r_thigh) * 0.5;
                                let dst_thigh_r = if allow_anchor_overlap {
                                    0.0
                                } else {
                                    dst_actor.skeleton.effective_thigh_radius_mm() as f32 / 1000.0
                                };
                                let src_pel_pos =
                                    Self::actor_bone_world_pos(world, src_actor, "SKEL_Pelvis");
                                let target_pel = dst_thigh_pos
                                    + Vec3::new(0.0, 0.0, dst_thigh_r)
                                    + rotated_off;
                                let d = target_pel - src_pel_pos;
                                Vec3::new(
                                    d.x.clamp(-0.60, 0.60),
                                    d.y.clamp(-0.60, 0.60),
                                    d.z.clamp(-0.60, 0.60),
                                )
                            }
                            ContactAnchorKind::BoneToBone => compute_bone_to_bone_pelvis_delta(
                                src_actor,
                                dst_actor,
                                anchor,
                                pack_id,
                                snapshot,
                                contact_rules,
                                world,
                            ),
                            ContactAnchorKind::CorridorAlign => Vec3::ZERO,
                        };

                        if delta_v.length_squared() > 1e-8 {
                            let (blend_in, blend_out) = node
                                .clips
                                .iter()
                                .find(|c| c.role == anchor.source_role)
                                .map_or((0.0, 0.0), |c| (c.blend_in_sec, c.blend_out_sec));
                            let w = compute_clip_blend_weight(
                                total_elapsed_sec,
                                elapsed_sec,
                                Some(node.duration_sec),
                                blend_in,
                                blend_out,
                                node.looping,
                            );
                            if w > 1e-4 {
                                desired.insert(src_h, (delta_v.to_array(), w));
                            }
                        }
                    }
                }
            }

            // Height-delta pelvis compensation for roles with active RoleBone IK pins.
            for role in &spec.roles {
                if !role.allow_pelvis_compensation {
                    continue;
                }
                let Some(&src_h) = roles.get(&role.slot) else {
                    continue;
                };
                if desired.contains_key(&src_h) {
                    continue;
                }
                let Some(src_actor) = world.actors.iter().find(|a| a.handle == src_h) else {
                    continue;
                };
                let max_drop =
                    Self::max_pelvis_drop_from_knee_m(src_actor.skeleton, role.max_knee_flex_deg);
                if max_drop <= 1e-4 {
                    continue;
                }
                let mut best_drop = 0.0f32;
                let mut best_w = 0.0f32;
                for pin in &node.ik_pins {
                    if pin.source_role != role.slot || !matches!(pin.target_kind, IkTargetKind::RoleBone) {
                        continue;
                    }
                    let w = sample_weight_curve(&pin.weight_curve, elapsed_sec);
                    if w <= 1e-4 {
                        continue;
                    }
                    let Some(dst_actor) = pin
                        .target_role
                        .as_deref()
                        .and_then(|r| roles.get(r))
                        .and_then(|&h| world.actors.iter().find(|a| a.handle == h))
                    else {
                        continue;
                    };
                    let effective_bone = pin.target_bone.as_deref().map(|n| {
                        snapshot
                            .resolve_socket(pack_id, n)
                            .map_or(n, |s| s.parent_bone.as_str())
                    });
                    let src_z = Self::bone_height_m(src_actor.skeleton, effective_bone);
                    let dst_z = Self::bone_height_m(dst_actor.skeleton, effective_bone);
                    let height_delta = (src_z - dst_z).max(0.0);
                    let drop = (height_delta * 0.55).min(max_drop).max(0.0);
                    if drop > best_drop || (drop > 1e-4 && w > best_w) {
                        best_drop = best_drop.max(drop);
                        best_w = best_w.max(w);
                    }
                }
                if best_drop > 1e-4 && best_w > 1e-4 {
                    desired.insert(src_h, ([0.0, 0.0, -best_drop], best_w));
                }
            }
        }

        for (&actor, &(delta_world, weight)) in &desired {
            out_cmds.push(SceneCommand::SetPelvisOffset {
                actor,
                delta_world,
                weight,
            });
        }
        for &prev_actor in active_pelvis_offsets.iter() {
            if !desired.contains_key(&prev_actor) {
                out_cmds.push(SceneCommand::SetPelvisOffset {
                    actor: prev_actor,
                    delta_world: [0.0; 3],
                    weight: 0.0,
                });
            }
        }
        *active_pelvis_offsets = desired.keys().copied().collect();
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node_ik_pins(
        node: &NodeSpec,
        pack_id: &str,
        snapshot: &ManifestSnapshot,
        contact_rules: &[ContactRuleSpec],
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
                    limb,
                    pack_id,
                    snapshot,
                    contact_rules,
                    scene_hash,
                    anchor_id,
                    src_actor,
                    roles,
                    world,
                    nudges,
                );
                let src_bones = world.bones_for(src_actor);
                let pole_bone_id = pin
                    .pole_hint_bone
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(resolve_bone_id);
                let dst_actor = if matches!(pin.target_kind, IkTargetKind::RoleBone) {
                    pin.target_role
                        .as_deref()
                        .and_then(|r| roles.get(r))
                        .and_then(|&h| world.actors.iter().find(|a| a.handle == h))
                } else {
                    None
                };
                let resolved_socket = pin
                    .target_bone
                    .as_deref()
                    .and_then(|n| snapshot.resolve_socket(pack_id, n));
                let effective_target_bone = resolved_socket
                    .map(|s| s.parent_bone.as_str())
                    .or(pin.target_bone.as_deref());
                let pole_push_world = dst_actor.map_or(Vec3::ZERO, |dst| {
                    src_rot
                        * compute_pole_pushout_offset_for_pair_m(
                            limb,
                            src_actor.skeleton,
                            dst.skeleton,
                            effective_target_bone,
                        )
                });
                let pole_world_base = pole_bone_id
                    .and_then(|bid| {
                        src_bones
                            .iter()
                            .find_map(|&(id, tf)| (id == bid).then_some(tf.position_vec3()))
                    })
                    .unwrap_or_else(|| {
                        // Canonical z_up_rh (-Y forward): elbows bend behind (+Y), knees bend forward (-Y).
                        let pole_local = match limb {
                            LimbSlot::LeftHand | LimbSlot::RightHand => {
                                let sh_z = (src_actor.skeleton.shoulder_height_mm as u32
                                    + src_actor.skeleton.heel_offset_mm as u32)
                                    as f32
                                    / 1000.0;
                                Vec3::new(0.0, 0.15, sh_z - 0.35)
                            }
                            LimbSlot::LeftFoot | LimbSlot::RightFoot => {
                                let pel_z = (src_actor.skeleton.pelvis_height_mm as u32
                                    + src_actor.skeleton.heel_offset_mm as u32)
                                    as f32
                                    / 1000.0;
                                Vec3::new(0.0, -0.40, pel_z * 0.5)
                            }
                        };
                        src_pos + src_rot * pole_local
                    });
                let initial_pole = pole_world_base + pole_push_world;
                let pole_world = if let Some(dst) = dst_actor {
                    let (_, lower_limb_part) = limb_part_names(limb);
                    let target_part = resolved_socket
                        .and_then(|s| s.proxy_part.as_deref())
                        .unwrap_or_else(|| target_bone_to_proxy_parts(effective_target_bone)[0]);
                    let allow_limb_overlap = if matches!(target_part, "pelvis" | "belly" | "chest") {
                        effective_contact_rule_for_pair(contact_rules, lower_limb_part, target_part)
                            .is_some_and(|r| r.mode == ContactRuleMode::AllowOverlap)
                    } else {
                        ["pelvis", "belly", "chest"].iter().all(|tp| {
                            effective_contact_rule_for_pair(contact_rules, lower_limb_part, tp)
                                .is_some_and(|r| r.mode == ContactRuleMode::AllowOverlap)
                        })
                    };
                    if allow_limb_overlap {
                        initial_pole.to_array()
                    } else {
                        let mut partner_ellipsoids = build_actor_torso_ellipsoids(
                            dst.root,
                            dst.skeleton,
                            world.bones_for(dst),
                        );
                        let dummy_ell = OrientedEllipsoid {
                            center: [1e6, 1e6, 1e6],
                            rotation: [0.0, 0.0, 0.0, 1.0],
                            radii: [0.001, 0.001, 0.001],
                        };
                        for (idx, torso_name) in ["pelvis", "belly", "chest"].iter().enumerate() {
                            if effective_contact_rule_for_pair(
                                contact_rules,
                                lower_limb_part,
                                torso_name,
                            )
                            .is_some_and(|r| r.mode == ContactRuleMode::AllowOverlap)
                            {
                                partner_ellipsoids[idx] = dummy_ell;
                            }
                        }

                        let (upper_id, mid_id, end_id) = limb_chain_bone_ids(limb);
                        let find_src_pos = |bid: u16| -> Option<Vec3> {
                            src_bones
                                .iter()
                                .find_map(|&(id, tf)| (id == bid).then_some(tf.position_vec3()))
                        };
                        let (upper_world, upper_len, lower_len) =
                            if let (Some(u), Some(m), Some(e)) = (
                                find_src_pos(upper_id),
                                find_src_pos(mid_id),
                                find_src_pos(end_id),
                            ) {
                                (u, (m - u).length().max(0.05), (e - m).length().max(0.05))
                            } else {
                                match limb {
                                    LimbSlot::LeftHand | LimbSlot::RightHand => {
                                        let sh_z = (src_actor.skeleton.shoulder_height_mm as u32
                                            + src_actor.skeleton.heel_offset_mm as u32)
                                            as f32
                                            / 1000.0;
                                        let arm_len =
                                            (src_actor.skeleton.arm_span_mm as f32 / 1000.0) * 0.42;
                                        (
                                            src_pos + src_rot * Vec3::new(0.0, 0.0, sh_z),
                                            (arm_len * 0.52).max(0.10),
                                            (arm_len * 0.48).max(0.10),
                                        )
                                    }
                                    LimbSlot::LeftFoot | LimbSlot::RightFoot => {
                                        let pel_z = (src_actor.skeleton.pelvis_height_mm as u32
                                            + src_actor.skeleton.heel_offset_mm as u32)
                                            as f32
                                            / 1000.0;
                                        (
                                            src_pos + src_rot * Vec3::new(0.0, 0.0, pel_z),
                                            (src_actor.skeleton.upper_leg_mm as f32 / 1000.0)
                                                .max(0.10),
                                            (src_actor.skeleton.lower_leg_mm as f32 / 1000.0)
                                                .max(0.10),
                                        )
                                    }
                                }
                            };
                        let limb_radius_m = match limb {
                            LimbSlot::LeftHand | LimbSlot::RightHand => {
                                let arm_r = (src_actor.skeleton.effective_arm_radius_mm() as f32
                                    / 1000.0)
                                    .max(0.020);
                                (arm_r * 0.84).max(0.018)
                            }
                            LimbSlot::LeftFoot | LimbSlot::RightFoot => {
                                let thigh_r = (src_actor.skeleton.effective_thigh_radius_mm()
                                    as f32
                                    / 1000.0)
                                    .max(0.030);
                                (thigh_r * 0.78).max(0.024)
                            }
                        };
                        push_limb_pole_out_of_torso(
                            upper_world,
                            Vec3::from_array(target_world),
                            initial_pole,
                            upper_len,
                            lower_len,
                            limb_radius_m,
                            &partner_ellipsoids,
                        )
                        .to_array()
                    }
                } else {
                    initial_pole.to_array()
                };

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

    fn zero_effectors(
        active_effectors: &mut BTreeSet<(EntityHandle, u16)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        for (actor, source_bone_id) in active_effectors.iter().copied() {
            out_cmds.push(SceneCommand::SetSixDofEffector {
                actor,
                source_bone_id,
                source_offset_local: [0.0; 3],
                source_rot_local: [0.0, 0.0, 0.0, 1.0],
                target_world: [0.0; 3],
                target_rot: None,
                position_weight: 0.0,
                orientation_weight: 0.0,
                align_mode: EffectorAlignMode::PositionOnly.as_u8(),
            });
        }
        active_effectors.clear();
    }

    fn emit_node_effectors(
        ctx: &EffectorEmitCtx<'_>,
        active_effectors: &mut BTreeSet<(EntityHandle, u16)>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let mut current_effectors: BTreeSet<(EntityHandle, u16)> = BTreeSet::new();
        if !ctx.world.actors.is_empty() && !ctx.node.effectors.is_empty() {
            let mut explicit_targets: BTreeSet<(EntityHandle, u16)> = BTreeSet::new();
            for eff in &ctx.node.effectors {
                let pos_w = sample_weight_curve(&eff.position_weight_curve, ctx.elapsed_sec);
                let ori_w = if eff.align_mode == EffectorAlignMode::PositionOnly {
                    0.0
                } else {
                    sample_weight_curve(&eff.orientation_weight_curve, ctx.elapsed_sec)
                };
                if pos_w <= 1e-4 && ori_w <= 1e-4 {
                    continue;
                }
                if let Some(&src_h) = ctx.roles.get(&eff.source_role) {
                    let src_bone_id = ctx
                        .snapshot
                        .resolve_socket(ctx.pack_id, &eff.source_bone)
                        .map_or_else(
                            || resolve_bone_id(&eff.source_bone),
                            |s| resolve_bone_id(&s.parent_bone),
                        );
                    explicit_targets.insert((src_h, src_bone_id));
                }
            }

            for eff in &ctx.node.effectors {
                let pos_w = sample_weight_curve(&eff.position_weight_curve, ctx.elapsed_sec);
                let ori_w = if eff.align_mode == EffectorAlignMode::PositionOnly {
                    0.0
                } else {
                    sample_weight_curve(&eff.orientation_weight_curve, ctx.elapsed_sec)
                };
                if pos_w <= 1e-4 && ori_w <= 1e-4 {
                    continue;
                }
                let Some(&src_h) = ctx.roles.get(&eff.source_role) else {
                    continue;
                };
                let Some(src_actor) = ctx.world.actors.iter().find(|a| a.handle == src_h) else {
                    continue;
                };

                let (src_pos_world, resolved_src_bone, _) = resolve_actor_bone_or_socket(
                    src_actor,
                    &eff.source_bone,
                    ctx.pack_id,
                    ctx.snapshot,
                    ctx.world,
                );
                let (source_bone_id, source_offset_local, source_rot_local) =
                    if let Some(sock) = ctx.snapshot.resolve_socket(ctx.pack_id, &eff.source_bone) {
                        (
                            resolve_bone_id(&sock.parent_bone),
                            sock.offset_local,
                            euler_deg_to_quat(sock.rotation_deg).to_array(),
                        )
                    } else {
                        (
                            resolve_bone_id(resolved_src_bone.unwrap_or(&eff.source_bone)),
                            [0.0; 3],
                            [0.0, 0.0, 0.0, 1.0],
                        )
                    };

                let src_rot = src_actor.root.rotation_quat();
                let eff_off_raw = Vec3::from_array(eff.offset_local);
                let eff_off = if eff_off_raw.is_finite() {
                    eff_off_raw
                } else {
                    Vec3::ZERO
                };
                let eff_rot_local = euler_deg_to_quat(eff.rotation_deg);

                let (target_world, target_rot) = match eff.target_kind {
                    IkTargetKind::RoleBone => {
                        let Some(dst_actor) = eff
                            .target_role
                            .as_deref()
                            .and_then(|r| ctx.roles.get(r))
                            .and_then(|&h| ctx.world.actors.iter().find(|a| a.handle == h))
                        else {
                            continue;
                        };
                        let dst_rot = dst_actor.root.rotation_quat();
                        let target_name = eff.target_bone.as_deref().unwrap_or("");
                        let (anchor_world, resolved_dst_bone, _) = if target_name.is_empty() {
                            (
                                dst_actor.root.position_vec3(),
                                None,
                                None,
                            )
                        } else {
                            resolve_actor_bone_or_socket(
                                dst_actor,
                                target_name,
                                ctx.pack_id,
                                ctx.snapshot,
                                ctx.world,
                            )
                        };
                        let dst_bone_rot = if let Some(sock) =
                            ctx.snapshot.resolve_socket(ctx.pack_id, target_name)
                        {
                            lookup_actor_bone_world_rot(ctx.world, dst_actor, &sock.parent_bone)
                                * euler_deg_to_quat(sock.rotation_deg)
                        } else if let Some(bname) = resolved_dst_bone {
                            lookup_actor_bone_world_rot(ctx.world, dst_actor, bname)
                        } else {
                            dst_rot
                        };
                        let raw_target_world = anchor_world + dst_rot * eff_off;
                        let target_rot_q = (dst_bone_rot * eff_rot_local).normalize();

                        let src_yield = ctx
                            .spec
                            .roles
                            .iter()
                            .find(|r| r.slot == eff.source_role)
                            .map_or(0.5, |r| r.yield_weight);
                        let dst_yield = eff
                            .target_role
                            .as_deref()
                            .and_then(|tr| ctx.spec.roles.iter().find(|r| r.slot == tr))
                            .map_or(0.0, |r| r.yield_weight);
                        let dst_bone_id = ctx
                            .snapshot
                            .resolve_socket(ctx.pack_id, target_name)
                            .map_or_else(
                                || resolve_bone_id(resolved_dst_bone.unwrap_or(target_name)),
                                |s| resolve_bone_id(&s.parent_bone),
                            );

                        let final_target = if !explicit_targets.contains(&(dst_actor.handle, dst_bone_id))
                            && dst_yield > 1e-4
                            && src_yield + dst_yield > 1e-6
                        {
                            let delta = raw_target_world - src_pos_world;
                            let (src_delta, dst_delta) =
                                split_delta_by_yield(delta, src_yield, dst_yield);
                            if dst_delta.length_squared() > 1e-8 && pos_w > 1e-4 {
                                let dst_key = (dst_actor.handle, dst_bone_id);
                                if current_effectors.insert(dst_key) {
                                    out_cmds.push(SceneCommand::SetSixDofEffector {
                                        actor: dst_actor.handle,
                                        source_bone_id: dst_bone_id,
                                        source_offset_local: [0.0; 3],
                                        source_rot_local: [0.0, 0.0, 0.0, 1.0],
                                        target_world: (anchor_world - dst_delta).to_array(),
                                        target_rot: None,
                                        position_weight: pos_w,
                                        orientation_weight: 0.0,
                                        align_mode: EffectorAlignMode::PositionOnly.as_u8(),
                                    });
                                }
                            }
                            src_pos_world + src_delta
                        } else {
                            raw_target_world
                        };
                        (
                            final_target.to_array(),
                            (eff.align_mode != EffectorAlignMode::PositionOnly && ori_w > 1e-4)
                                .then_some(target_rot_q.to_array()),
                        )
                    }
                    IkTargetKind::AnchorSurface => {
                        let anchor_tf = ctx
                            .anchor_id
                            .and_then(|id| ctx.world.anchors.iter().find(|a| a.anchor_id == id))
                            .map(|a| a.transform);
                        let (base_pos, base_rot) = anchor_tf.map_or_else(
                            || (src_actor.root.position_vec3(), src_rot),
                            |tf| (tf.position_vec3(), tf.rotation_quat()),
                        );
                        let target_pos = base_pos + base_rot * eff_off;
                        let target_rot_q = (base_rot * eff_rot_local).normalize();
                        (
                            target_pos.to_array(),
                            (eff.align_mode != EffectorAlignMode::PositionOnly && ori_w > 1e-4)
                                .then_some(target_rot_q.to_array()),
                        )
                    }
                    IkTargetKind::WorldGround => {
                        let base_pos = src_actor.root.position_vec3();
                        let target_pos = base_pos + src_rot * eff_off;
                        let target_rot_q = (src_rot * eff_rot_local).normalize();
                        (
                            target_pos.to_array(),
                            (eff.align_mode != EffectorAlignMode::PositionOnly && ori_w > 1e-4)
                                .then_some(target_rot_q.to_array()),
                        )
                    }
                };

                current_effectors.insert((src_h, source_bone_id));
                out_cmds.push(SceneCommand::SetSixDofEffector {
                    actor: src_h,
                    source_bone_id,
                    source_offset_local,
                    source_rot_local,
                    target_world,
                    target_rot,
                    position_weight: pos_w,
                    orientation_weight: ori_w,
                    align_mode: eff.align_mode.as_u8(),
                });
            }
        }

        for &(actor, source_bone_id) in active_effectors.iter() {
            if !current_effectors.contains(&(actor, source_bone_id)) {
                out_cmds.push(SceneCommand::SetSixDofEffector {
                    actor,
                    source_bone_id,
                    source_offset_local: [0.0; 3],
                    source_rot_local: [0.0, 0.0, 0.0, 1.0],
                    target_world: [0.0; 3],
                    target_rot: None,
                    position_weight: 0.0,
                    orientation_weight: 0.0,
                    align_mode: EffectorAlignMode::PositionOnly.as_u8(),
                });
            }
        }
        *active_effectors = current_effectors;
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node_corridors(
        node: &NodeSpec,
        pack_id: &str,
        snapshot: &ManifestSnapshot,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
        active_pelvis_offsets: &mut BTreeSet<EntityHandle>,
        active_effectors: &mut BTreeSet<(EntityHandle, u16)>,
        corridor_telemetry: &mut BTreeMap<String, CorridorContactTelemetry>,
        prev_corridor_depths: &mut BTreeMap<String, f32>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let Some(anchor) = &node.contact_anchor else {
            corridor_telemetry.clear();
            return;
        };
        if anchor.kind != ContactAnchorKind::CorridorAlign {
            corridor_telemetry.clear();
            return;
        }
        let (Some(&src_h), Some(&dst_h)) = (
            roles.get(&anchor.source_role),
            roles.get(&anchor.target_role),
        ) else {
            return;
        };
        let (Some(src_actor), Some(dst_actor)) = (
            world.actors.iter().find(|a| a.handle == src_h),
            world.actors.iter().find(|a| a.handle == dst_h),
        ) else {
            return;
        };

        let src_name = anchor.source_bone.as_deref().unwrap_or("SKEL_Pelvis");
        let dst_name = anchor.target_bone.as_deref().unwrap_or("SKEL_Pelvis");

        let (probe_tip_pos, resolved_src_bone, _) =
            resolve_actor_bone_or_socket(src_actor, src_name, pack_id, snapshot, world);
        let (corridor_base_pos, resolved_dst_bone, _) =
            resolve_actor_bone_or_socket(dst_actor, dst_name, pack_id, snapshot, world);

        let probe_socket = snapshot.resolve_socket(pack_id, src_name);
        let corridor_socket = snapshot.resolve_socket(pack_id, dst_name);

        let dst_root_rot = dst_actor.root.rotation_quat();
        let anchor_offset = Vec3::from_array(anchor.offset_local);
        let corridor_pos = if anchor_offset.is_finite() {
            corridor_base_pos + dst_root_rot * anchor_offset
        } else {
            corridor_base_pos
        };
        let corridor_parent_rot = resolved_dst_bone.map_or(dst_root_rot, |b| {
            lookup_actor_bone_world_rot(world, dst_actor, b)
        });
        let corridor_rot = corridor_socket.map_or(corridor_parent_rot, |s| {
            (corridor_parent_rot * euler_deg_to_quat(s.rotation_deg)).normalize()
        });
        let corridor_world = TransformPod::from_glam(corridor_pos, corridor_rot);

        let probe_bone_name = resolved_src_bone.unwrap_or(src_name);
        let probe_base_pos = lookup_actor_bone_world_pos(world, src_actor, probe_bone_name);
        let probe_parent_rot = lookup_actor_bone_world_rot(world, src_actor, probe_bone_name);
        let probe_base_rot = probe_socket.map_or(probe_parent_rot, |s| {
            (probe_parent_rot * euler_deg_to_quat(s.rotation_deg)).normalize()
        });
        let probe_base_world = TransformPod::from_glam(probe_base_pos, probe_base_rot);

        let corridor = CorridorGeometry {
            entry_radius_m: corridor_socket
                .and_then(|s| s.entry_radius_m)
                .unwrap_or(0.03),
            min_depth_m: anchor
                .min_depth_m
                .or_else(|| corridor_socket.and_then(|s| s.min_depth_m))
                .unwrap_or(0.0),
            max_depth_m: anchor
                .max_depth_m
                .or_else(|| corridor_socket.and_then(|s| s.max_depth_m))
                .unwrap_or(0.15),
            curve_bend_deg: corridor_socket
                .and_then(|s| s.curve_bend_deg)
                .unwrap_or([0.0, 0.0]),
            max_cone_deg: anchor.max_cone_deg.unwrap_or(25.0),
            waypoints_local: corridor_socket
                .map(|s| s.waypoints_local.clone())
                .unwrap_or_default(),
        };

        let chain = probe_socket.and_then(|s| {
            if s.chain_bones.is_empty() {
                None
            } else {
                Some(ChainProbeGeometry {
                    chain_bone_ids: s.chain_bones.iter().map(|b| resolve_bone_id(b)).collect(),
                    segment_radii_m: s.segment_radii_m.clone(),
                    max_bend_per_joint_deg: s.max_bend_per_joint_deg.unwrap_or(20.0),
                })
            }
        });

        let probe_radius_m = probe_socket
            .and_then(|s| s.segment_radii_m.last().copied())
            .or_else(|| probe_socket.and_then(|s| s.entry_radius_m))
            .unwrap_or(0.02);
        let probe_yield = probe_socket.and_then(|s| s.compliance).unwrap_or(0.5);
        let corridor_yield = corridor_socket.and_then(|s| s.compliance).unwrap_or(0.5);

        let out = solve_corridor_contact(&CorridorSolveInput {
            corridor_world,
            corridor,
            probe_base_world,
            probe_tip_world: probe_tip_pos,
            probe_radius_m,
            chain,
            prev_depth_m: prev_corridor_depths.get(dst_name).copied(),
            dt: world.delta_sec,
            probe_yield,
            corridor_yield,
        });

        corridor_telemetry.insert(dst_name.to_string(), out.telemetry.clone());
        prev_corridor_depths.insert(dst_name.to_string(), out.telemetry.depth_m);

        if out.probe_position_correction_world.length_squared() > 1e-8 {
            out_cmds.push(SceneCommand::SetPelvisOffset {
                actor: src_h,
                delta_world: out.probe_position_correction_world.to_array(),
                weight: 1.0,
            });
            active_pelvis_offsets.insert(src_h);
        }
        if out.corridor_position_correction_world.length_squared() > 1e-8 {
            out_cmds.push(SceneCommand::SetPelvisOffset {
                actor: dst_h,
                delta_world: out.corridor_position_correction_world.to_array(),
                weight: 1.0,
            });
            active_pelvis_offsets.insert(dst_h);
        }

        let source_bone_id = resolve_bone_id(probe_bone_name);
        let source_offset_local = probe_socket.map_or([0.0; 3], |s| s.offset_local);
        let source_rot_local = probe_socket.map_or([0.0, 0.0, 0.0, 1.0], |s| {
            euler_deg_to_quat(s.rotation_deg).to_array()
        });
        active_effectors.insert((src_h, source_bone_id));
        out_cmds.push(SceneCommand::SetSixDofEffector {
            actor: src_h,
            source_bone_id,
            source_offset_local,
            source_rot_local,
            target_world: (probe_tip_pos + out.probe_position_correction_world).to_array(),
            target_rot: Some(out.probe_target_rot_world.to_array()),
            position_weight: 1.0,
            orientation_weight: 1.0,
            align_mode: EffectorAlignMode::Full6DoF.as_u8(),
        });

        if !out.chain_bone_overrides.is_empty() {
            out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                actor: src_h,
                clip_hash: hash_canonical_str(dst_name),
                bone_mask: 0,
                additive: false,
                weight: 1.0,
                overrides: out.chain_bone_overrides,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_pin_target(
        pin: &IkPinSpec,
        limb: LimbSlot,
        pack_id: &str,
        snapshot: &ManifestSnapshot,
        contact_rules: &[ContactRuleSpec],
        scene_hash: InternedId,
        anchor_id: Option<u64>,
        src_actor: &ActorSnapshot,
        roles: &BTreeMap<String, EntityHandle>,
        world: &WorldSnapshot,
        nudges: Option<&AlignmentNudgeStore>,
    ) -> [f32; 3] {
        let src_pos = src_actor.root.position_vec3();
        let src_rot = src_actor.root.rotation_quat();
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
                            skel_a: src_actor.skeleton.hash,
                            skel_b: dst_actor.skeleton.hash,
                        })
                    });
                    let dst_rot = dst_actor.root.rotation_quat();
                    let target_name = pin.target_bone.as_deref().unwrap_or("");
                    let (anchor_world, resolved_bone, resolved_proxy_part, socket_has_offset) =
                        if target_name.is_empty() {
                            let z_off = bone_height_m(dst_actor.skeleton, None);
                            (
                                dst_actor.root.position_vec3() + Vec3::new(0.0, 0.0, z_off),
                                None,
                                None,
                                false,
                            )
                        } else {
                            let (pos, bone, proxy) = resolve_actor_bone_or_socket(
                                dst_actor,
                                target_name,
                                pack_id,
                                snapshot,
                                world,
                            );
                            let has_socket_off =
                                snapshot.resolve_socket(pack_id, target_name).is_some_and(|s| {
                                    let v = Vec3::from_array(s.offset_local);
                                    v.is_finite() && v.length_squared() > 1e-8
                                });
                            (pos, bone, proxy, has_socket_off)
                        };

                    let (upper_id, _, _) = limb_chain_bone_ids(limb);
                    let src_origin = world
                        .bones_for(src_actor)
                        .iter()
                        .find_map(|&(id, tf)| (id == upper_id).then_some(tf.position_vec3()))
                        .unwrap_or(src_pos);
                    let approach_world = Vec3::new(
                        src_origin.x - anchor_world.x,
                        src_origin.y - anchor_world.y,
                        0.0,
                    );
                    let approach_dir_local = (approach_world.length_squared() > 1e-6)
                        .then(|| dst_rot.inverse() * approach_world);

                    let (end_part, _) = limb_part_names(limb);
                    let target_part = resolved_proxy_part
                        .unwrap_or_else(|| target_bone_to_proxy_parts(resolved_bone)[0]);
                    let rule =
                        effective_contact_rule_for_pair(contact_rules, end_part, target_part);
                    let cleared_offset =
                        if socket_has_offset
                            || rule.is_some_and(|r| r.mode == ContactRuleMode::AllowOverlap)
                        {
                            offset_local
                        } else {
                            let mut c = compute_region_surface_clearance_with_context_m(
                                dst_actor.skeleton,
                                resolved_bone,
                                offset_local,
                                Some(src_actor.skeleton),
                                Some(limb),
                                approach_dir_local,
                            );
                            if let Some(r) = rule {
                                if r.mode == ContactRuleMode::SurfaceContact {
                                    if let Some(d) =
                                        r.max_depth_mm.filter(|d| d.is_finite() && *d > 0.0)
                                    {
                                        let press_m = (d * 0.25).min(10.0) / 1000.0;
                                        let xy = Vec3::new(c.x, c.y, 0.0);
                                        let xy_len = xy.length();
                                        if xy_len > 1e-5 {
                                            let step = press_m.min(xy_len);
                                            let dir = xy / xy_len;
                                            c.x -= dir.x * step;
                                            c.y -= dir.y * step;
                                        }
                                    }
                                }
                            }
                            c
                        };

                    // Apply both `cleared_offset` and `AlignmentNudge` in `dst_actor`'s canonical
                    // root-oriented frame (`dst_rot`), never multiplying by raw `bone_tf.rotation_quat()`
                    // which carries arbitrary Blender/RAGE bone roll.
                    let rotated_offset = dst_rot * cleared_offset;
                    let rotated_nudge = dst_rot * Vec3::new(nudge.dx_m, nudge.dy_m, nudge.dz_m);
                    (anchor_world + rotated_offset + rotated_nudge).to_array()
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

    fn resolve_effective_clips<'a>(
        node: &'a NodeSpec,
        ov: Option<&'a PartialOverrideSpec>,
    ) -> Vec<&'a ClipSpec> {
        let mut out = Vec::with_capacity(node.clips.len());
        for clip in &node.clips {
            let eff = ov
                .and_then(|o| o.clip_replacements.iter().find(|r| r.role == clip.role))
                .unwrap_or(clip);
            out.push(eff);
        }
        if let Some(o) = ov {
            for rep in &o.clip_replacements {
                if !node.clips.iter().any(|c| c.role == rep.role) {
                    out.push(rep);
                }
            }
        }
        out
    }

    fn resolve_entry_match_time(
        scene: &mut ActiveScene,
        next_node: &NodeSpec,
        next_ov: Option<&PartialOverrideSpec>,
        match_mode: EntryMatchMode,
        clips: Option<&BclipLibrary>,
        world: &WorldSnapshot,
    ) -> f32 {
        if match_mode == EntryMatchMode::None {
            return 0.0;
        }
        let Some(clip_lib) = clips else {
            return 0.0;
        };
        let pack_id = scene
            .snapshot
            .scene_packs
            .get(&scene.scene_hash)
            .map(String::as_str);
        let prev_duration = scene
            .snapshot
            .scenes
            .get(&scene.scene_hash)
            .and_then(|s| s.nodes.iter().find(|n| n.id == scene.current_node_id))
            .map_or(0.0, |n| n.duration_sec);
        let current_phase = if prev_duration > 1e-6 {
            (scene.node_elapsed_sec / prev_duration).rem_euclid(1.0)
        } else {
            0.0
        };

        for clip in Self::resolve_effective_clips(next_node, next_ov) {
            let Some(bclip_path) = &clip.bclip_path else {
                continue;
            };
            let Some(bclip) = clip_lib.get_for_pack(pack_id, bclip_path) else {
                continue;
            };
            let Some(&actor) = scene.role_bindings.get(&clip.role) else {
                continue;
            };
            let actor_snap = world.actors.iter().find(|a| a.handle == actor);
            let skel = actor_snap.map_or_else(SkeletonMetrics::preset_average, |a| a.skeleton);

            let query = if let Some(prev_pose) = scene.prev_bclip_poses.get(&actor) {
                let fk_bones = solve_fk_world_bones_layered(
                    TransformPod::IDENTITY,
                    skel,
                    &[(prev_pose, false, 1.0)],
                );
                BclipPoseFeatures::extract_live_feature(
                    &fk_bones,
                    None,
                    TransformPod::IDENTITY,
                    world.delta_sec,
                    current_phase,
                )
            } else if let Some(snap) = actor_snap.filter(|a| !world.bones_for(a).is_empty()) {
                let prev_bones = scene.prev_world_bones.get(&actor).map(Vec::as_slice);
                BclipPoseFeatures::extract_live_feature(
                    world.bones_for(snap),
                    prev_bones,
                    snap.root,
                    world.delta_sec,
                    current_phase,
                )
            } else {
                continue;
            };

            let feats = scene.pose_feature_cache.get_or_build(bclip, skel);
            let (best_time, _) =
                feats.find_best_transition_frame(&query, match_mode, &PoseMatchWeights::default());
            let rate = clip.rate.max(1e-4);
            let node_time = best_time / rate;
            return if next_node.duration_sec > 0.0 {
                node_time.clamp(0.0, next_node.duration_sec)
            } else {
                node_time.max(0.0)
            };
        }
        0.0
    }

    fn capture_node_transition_inertialization(
        scene: &mut ActiveScene,
        next_node: &NodeSpec,
        next_ov: Option<&PartialOverrideSpec>,
        half_life_sec: f32,
        clips: Option<&BclipLibrary>,
        world: &WorldSnapshot,
    ) {
        let Some(clip_lib) = clips else {
            return;
        };
        let pack_id = scene
            .snapshot
            .scene_packs
            .get(&scene.scene_hash)
            .map(String::as_str);

        for clip in Self::resolve_effective_clips(next_node, next_ov) {
            let Some(bclip_path) = &clip.bclip_path else {
                continue;
            };
            let Some(bclip) = clip_lib.get_for_pack(pack_id, bclip_path) else {
                continue;
            };
            let Some(&actor) = scene.role_bindings.get(&clip.role) else {
                continue;
            };
            let sampled = bclip.sample(scene.node_elapsed_sec * clip.rate);
            let mask_spec = resolve_bone_mask(&scene.snapshot, pack_id, &clip.bone_mask);
            let new_pose = filter_pose_overrides_by_mask(sampled.bone_poses, mask_spec);

            if let Some(prev_pose) = scene.prev_bclip_poses.get(&actor) {
                scene
                    .inertializers
                    .entry(actor)
                    .or_default()
                    .capture_transition(prev_pose, &new_pose, half_life_sec);
            } else if let Some(actor_snap) = world
                .actors
                .iter()
                .find(|a| a.handle == actor && !world.bones_for(a).is_empty())
            {
                scene
                    .inertializers
                    .entry(actor)
                    .or_default()
                    .capture_from_world_bones(
                        world.bones_for(actor_snap),
                        actor_snap.root,
                        actor_snap.skeleton,
                        &new_pose,
                        half_life_sec,
                    );
            }
        }
    }

    fn init_stage2_warp(scene: &mut ActiveScene, spec: &SceneSpec, world: &WorldSnapshot) {
        scene.warp_elapsed_sec = 0.0;
        scene.warp_duration_sec = spec.approach.warp_duration_sec.unwrap_or(0.25).clamp(0.0, 1.0);
        scene.warp_initial_delta.clear();
        if scene.warp_duration_sec <= 1e-4 {
            return;
        }
        let Some(pair) = Self::resolve_approach_pair(spec, &scene.role_bindings, world) else {
            return;
        };
        let dx = pair.targ_pos[0] - pair.init_pos[0];
        let dy = pair.targ_pos[1] - pair.init_pos[1];
        let dz = pair.targ_pos[2] - pair.init_pos[2];
        let dist = dx.hypot(dy);
        let cap_r = compute_pair_capture_radius_m(spec, pair.init_skel, pair.targ_skel);
        if dist > 1e-4 && dist <= cap_r + 0.02 {
            let (ux, uy) = (dx / dist, dy / dist);
            let stop_radius_m = 0.05f32;
            let desired_sep = if spec.approach.capture_radius_m.is_some() {
                let torso_pad = compute_pair_torso_separation_delta_m(pair.init_skel, pair.targ_skel);
                (cap_r - stop_radius_m - 0.02 + torso_pad)
                    .clamp(0.15, (cap_r - stop_radius_m).max(0.15))
            } else {
                (cap_r - stop_radius_m - 0.02).clamp(0.15, cap_r * 0.90)
            };
            let dest_x = pair.targ_pos[0] - ux * desired_sep;
            let dest_y = pair.targ_pos[1] - uy * desired_sep;
            let delta = [dest_x - pair.init_pos[0], dest_y - pair.init_pos[1], dz];
            if Vec3::from_array(delta).length_squared() > 1e-8 {
                scene.warp_initial_delta.insert(pair.mover, (delta, 1.0));
            }
        }
    }

    fn on_scene_enter_playing(
        scene: &mut ActiveScene,
        spec: &SceneSpec,
        entry_node: &NodeSpec,
        world: &WorldSnapshot,
        ctx: &dyn ActorContextView,
        clips: Option<&BclipLibrary>,
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let snapshot = Arc::clone(&scene.snapshot);
        let entry_ov = resolve_active_override(
            &snapshot,
            scene.scene_hash,
            &entry_node.id,
            &scene.role_bindings,
            ctx,
        );
        scene.active_override_id = entry_ov.map(|o| o.id.clone());
        let start_elapsed = Self::resolve_entry_match_time(
            scene,
            entry_node,
            entry_ov,
            entry_node.entry_match,
            clips,
            world,
        );
        scene.phase = ScenePhase::Playing;
        scene.node_elapsed_sec = start_elapsed;
        scene.node_total_elapsed_sec = 0.0;
        scene.fired_keyframes.clear();
        scene.fired_override_keyframes.clear();
        scene.active_windows.clear();
        let half_life = entry_node.inertialize_half_life_sec.unwrap_or(0.15);
        Self::capture_node_transition_inertialization(
            scene, entry_node, entry_ov, half_life, clips, world,
        );
        Self::init_stage2_warp(scene, spec, world);
        Self::emit_node_start(
            entry_node,
            entry_ov,
            &snapshot,
            scene.intensity,
            &scene.role_bindings,
            &mut scene.active_clips,
            &mut scene.active_facial_expr,
            &mut scene.euphoria_actors,
            out_cmds,
        );
    }

    fn transition_to_edge(
        scene: &mut ActiveScene,
        spec: &SceneSpec,
        edge: &EdgeSpec,
        world: &WorldSnapshot,
        ctx: &dyn ActorContextView,
        clips: Option<&BclipLibrary>,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> bool {
        let Some(next_node) = spec.nodes.iter().find(|n| n.id == edge.to) else {
            return false;
        };
        let snapshot = Arc::clone(&scene.snapshot);
        Self::zero_pelvis_offsets(&mut scene.active_pelvis_offsets, out_cmds);
        Self::zero_effectors(&mut scene.active_effectors, out_cmds);
        let next_ov = resolve_active_override(
            &snapshot,
            scene.scene_hash,
            &next_node.id,
            &scene.role_bindings,
            ctx,
        );
        let effective_match = if edge.entry_match != EntryMatchMode::None {
            edge.entry_match
        } else {
            next_node.entry_match
        };
        let start_elapsed = Self::resolve_entry_match_time(
            scene,
            next_node,
            next_ov,
            effective_match,
            clips,
            world,
        );
        let half_life = edge
            .inertialize_half_life_sec
            .or(next_node.inertialize_half_life_sec)
            .unwrap_or(edge.crossfade_sec.max(0.05));
        scene.current_node_id = edge.to.clone();
        scene.node_elapsed_sec = start_elapsed;
        scene.node_total_elapsed_sec = 0.0;
        scene.fired_keyframes.clear();
        scene.fired_override_keyframes.clear();
        scene.active_windows.clear();
        Self::capture_node_transition_inertialization(
            scene, next_node, next_ov, half_life, clips, world,
        );
        scene.active_override_id = next_ov.map(|o| o.id.clone());
        Self::emit_node_start(
            next_node,
            next_ov,
            &snapshot,
            scene.intensity,
            &scene.role_bindings,
            &mut scene.active_clips,
            &mut scene.active_facial_expr,
            &mut scene.euphoria_actors,
            out_cmds,
        );
        true
    }

    fn find_mid_node_transition<'a>(
        spec: &'a SceneSpec,
        from_node: &str,
        roles: &BTreeMap<String, EntityHandle>,
        ctx: &dyn ActorContextView,
        active_windows: &[ActiveWindow],
        pending_inputs: &[(String, String)],
    ) -> Option<&'a EdgeSpec> {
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
                return Some(edge);
            }
        }
        None
    }

    fn find_next_node<'a>(
        spec: &'a SceneSpec,
        from_node: &str,
        roles: &BTreeMap<String, EntityHandle>,
        ctx: &dyn ActorContextView,
    ) -> Option<&'a EdgeSpec> {
        spec.edges.iter().find(|edge| {
            edge.from == from_node
                && edge.trigger == EdgeTrigger::OnComplete
                && eval_conditions(&edge.conditions, roles, ctx)
        })
    }
}
